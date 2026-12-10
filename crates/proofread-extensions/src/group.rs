//! The host/plugin grouping boundary: the review a plugin organizes, the
//! ordered groups it returns, and who owns either of them.
//!
//! Grouping is its own contribution family. A plugin declares one grouping
//! provider and computes groups through a native [`GROUPING_COMPONENT`] host
//! element, exactly as a comparison tool computes through its own element; the
//! two never share a contribution, a request, or a result. The provider names
//! groups, and the host validates them against the review it supplied.
//!
//! # Ownership and order
//!
//! A group request belongs to one plugin load (the session token the host
//! issued), one registered provider, and one review generation. Only a result
//! that echoes the current generation and only references that resolve against
//! the supplied review are stored; an obsolete or foreign result is refused
//! instead of displayed. Provider order is preserved exactly: the host never
//! sorts groups, renumbers them, or resolves a reference by list position.
//!
//! # Bounded plain data
//!
//! The request is a bounded, positional plain-data description of the review
//! (source identity, then each comparison's identity, snapshot pair, and
//! changed files). The result is a bounded object whose every field is checked
//! before it reaches the review outline: unknown fields, missing fields,
//! duplicate group identities, unknown comparisons, a mismatched snapshot
//! pair, an unknown file, and any value over its bound are refused with the
//! offending group named.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_shell::{ComponentDataValue, HostArguments, HostError, HostResult, HostValue};
use proofread_review::{
    Comparison, ComparisonId, FileId, GroupId, GroupReference, REVIEW_GROUP_CONTRACT_VERSION,
    ReviewGroup, ReviewGroups, SnapshotId,
};
use proofread_review_id::ReviewSource;

use crate::bridge::BridgeState;

/// The `HostModule` function a plugin calls to declare its grouping provider.
pub const GROUPING_HOST_FUNCTION: &str = "register_grouping_provider";

/// The native component a plugin constructs with its group computation.
pub const GROUPING_COMPONENT: &str = "GroupingSurface";

/// The schema string a review-group result must carry.
pub const GROUPS_SCHEMA: &str = "proofread.review-groups/1";

/// The most review comparisons one group request describes.
const MAX_CONTEXT_COMPARISONS: usize = 256;

/// The most changed files one described comparison carries.
const MAX_CONTEXT_FILES: usize = 512;

/// The longest review identity, path, or comparison reference this boundary
/// carries.
const MAX_REVIEW_ID: usize = 256;

/// The longest provider identity.
const MAX_PROVIDER_ID: usize = 64;

/// The longest provider title.
const MAX_PROVIDER_TITLE: usize = 64;

/// The most groups one provider may return.
const MAX_GROUPS: usize = 8;

/// The longest group identity.
const MAX_GROUP_ID: usize = 64;

/// The longest group title.
const MAX_GROUP_TITLE: usize = 80;

/// The longest group explanation.
const MAX_GROUP_EXPLANATION: usize = 400;

/// The most references one group may carry.
const MAX_REFERENCES: usize = 8;

/// The most selected files one reference may carry.
const MAX_REFERENCE_FILES: usize = 16;

/// One grouping provider a plugin declared while loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupingProviderContribution {
    id: String,
    title: String,
}

impl GroupingProviderContribution {
    /// The provider's stable identity within its plugin.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The title the review outline names the provider by.
    pub fn title(&self) -> &str {
        &self.title
    }
}

/// Why a grouping provider's result could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginGroupError {
    message: String,
}

impl PluginGroupError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The diagnostic the review outline shows.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// The review outline's whole state: what the loaded grouping provider
/// supplied for the current review, or why it supplied nothing.
///
/// Presentation reads this instead of reaching into the bridge, so the band
/// that navigates groups never also owns comparison computation.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GroupingState {
    /// No loaded plugin contributes a grouping provider.
    Unavailable,
    /// A provider is registered but no review is open for it to organize.
    ///
    /// The workspace suspends grouping while the active source has no review
    /// to describe (a local repository, for example). Nothing is being
    /// computed, so the outline must not claim to be loading.
    Suspended {
        /// The registered provider's identity.
        provider: String,
    },
    /// A provider is registered and the review's groups are being computed.
    Loading {
        /// The registered provider's identity.
        provider: String,
    },
    /// The provider returned no group for this review.
    Empty {
        /// The registered provider's identity.
        provider: String,
    },
    /// The provider returned groups that were validated against the review.
    Ready {
        /// The registered provider's identity.
        provider: String,
        /// The groups, in the provider's order.
        groups: ReviewGroups,
    },
    /// The provider's result was refused; the outline names why.
    Failed {
        /// The registered provider's identity, when one is registered.
        provider: Option<String>,
        /// The refusal, in words the outline can show.
        message: String,
    },
}

impl GroupingState {
    /// The registered provider's identity, when a plugin contributes one.
    pub fn provider_id(&self) -> Option<&str> {
        match self {
            Self::Unavailable => None,
            Self::Suspended { provider }
            | Self::Loading { provider }
            | Self::Empty { provider }
            | Self::Ready { provider, .. } => Some(provider),
            Self::Failed { provider, .. } => provider.as_deref(),
        }
    }

    /// The validated groups, when the provider returned any.
    pub fn groups(&self) -> Option<&ReviewGroups> {
        match self {
            Self::Ready { groups, .. } => Some(groups),
            _ => None,
        }
    }

    /// The refusal, when the provider's result could not be used.
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Failed { message, .. } => Some(message),
            _ => None,
        }
    }

    /// Whether a grouping provider is present at all.
    pub fn is_available(&self) -> bool {
        !matches!(self, Self::Unavailable)
    }
}

/// One changed file of the review a grouping provider organizes.
#[derive(Clone, Debug)]
pub(crate) struct GroupFile {
    id: String,
    path: String,
    status: &'static str,
}

impl GroupFile {
    /// The file's stable identity within its comparison.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The path the provider may match on.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// How the file changed, from the comparison's own sides.
    pub(crate) fn status(&self) -> &'static str {
        self.status
    }
}

/// One comparison of the review a grouping provider organizes.
#[derive(Clone, Debug)]
pub(crate) struct GroupComparison {
    id: String,
    original: String,
    modified: String,
    files: Vec<GroupFile>,
}

impl GroupComparison {
    /// The comparison's stable identity.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The original snapshot identity.
    pub(crate) fn original(&self) -> &str {
        &self.original
    }

    /// The modified snapshot identity.
    pub(crate) fn modified(&self) -> &str {
        &self.modified
    }

    /// The comparison's changed files.
    pub(crate) fn files(&self) -> &[GroupFile] {
        &self.files
    }

    fn file(&self, id: &str) -> Option<&GroupFile> {
        self.files.iter().find(|file| file.id == id)
    }
}

/// The bounded description of one review a grouping provider organizes.
///
/// It carries only what a grouping provider needs to name meaning: stable
/// identities and paths. No Git handle, file content, or repository path is
/// part of it.
#[derive(Clone, Debug)]
pub(crate) struct GroupContext {
    source: String,
    comparisons: Vec<GroupComparison>,
}

impl GroupContext {
    /// Describes the review the workspace currently shows.
    ///
    /// A review that cannot be described within this boundary is refused with
    /// the name of the limit rather than being truncated.
    pub(crate) fn from_review<'a>(
        source: &ReviewSource,
        comparisons: impl IntoIterator<Item = &'a Comparison>,
    ) -> Result<Self, String> {
        let source = source.id().as_str().to_owned();
        if source.is_empty() || source.chars().count() > MAX_REVIEW_ID {
            return Err(format!(
                "the review identity must be 1..={MAX_REVIEW_ID} characters"
            ));
        }
        let mut described = Vec::new();
        for comparison in comparisons {
            if described.len() >= MAX_CONTEXT_COMPARISONS {
                return Err(format!(
                    "this review carries more than {MAX_CONTEXT_COMPARISONS} comparisons, \
                     which is more than the grouping boundary describes"
                ));
            }
            let id = comparison.id().as_str().to_owned();
            ensure_review_id(&id, "comparison")?;
            let original = comparison.original().id().as_str().to_owned();
            ensure_review_id(&original, "original snapshot")?;
            let modified = comparison.modified().id().as_str().to_owned();
            ensure_review_id(&modified, "modified snapshot")?;
            let mut files = Vec::with_capacity(comparison.files().len());
            for file in comparison.files() {
                if files.len() >= MAX_CONTEXT_FILES {
                    return Err(format!(
                        "comparison `{id}` carries more than {MAX_CONTEXT_FILES} files, \
                         which is more than the grouping boundary describes"
                    ));
                }
                let file_id = file.id().as_str().to_owned();
                ensure_review_id(&file_id, "file")?;
                let path = file.path().to_owned();
                ensure_review_id(&path, "file path")?;
                files.push(GroupFile {
                    id: file_id,
                    path,
                    status: match file.status() {
                        proofread_review::FileStatus::Added => "added",
                        proofread_review::FileStatus::Deleted => "deleted",
                        proofread_review::FileStatus::Modified => "modified",
                        _ => "changed",
                    },
                });
            }
            described.push(GroupComparison {
                id,
                original,
                modified,
                files,
            });
        }
        Ok(Self {
            source,
            comparisons: described,
        })
    }

    /// The review's stable source identity.
    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    /// The review's comparisons, in review order.
    pub(crate) fn comparisons(&self) -> &[GroupComparison] {
        &self.comparisons
    }

    /// One described comparison by identity.
    pub(crate) fn comparison(&self, id: &str) -> Option<&GroupComparison> {
        self.comparisons.iter().find(|held| held.id == id)
    }
}

fn ensure_review_id(value: &str, what: &str) -> Result<(), String> {
    if value.is_empty() || value.chars().count() > MAX_REVIEW_ID {
        return Err(format!(
            "the {what} identity must be 1..={MAX_REVIEW_ID} characters; got {} characters",
            value.chars().count()
        ));
    }
    Ok(())
}

/// The request the current grouping provider answers.
#[derive(Clone, Debug)]
pub(crate) struct GroupRequest {
    generation: u64,
    provider: String,
    context: GroupContext,
}

impl GroupRequest {
    /// The review generation this request describes.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// The provider that must answer it.
    pub(crate) fn provider(&self) -> &str {
        &self.provider
    }

    /// The review the provider organizes.
    pub(crate) fn context(&self) -> &GroupContext {
        &self.context
    }
}

/// Everything the grouping family owns.
#[derive(Default)]
pub(crate) struct GroupState {
    provider: Option<GroupingProviderContribution>,
    /// The review the workspace is showing. It belongs to the review, not to
    /// a plugin load, so the same open review is re-offered to a provider
    /// approved later.
    context: Option<GroupContext>,
    /// Why the open review could not be described to a provider at all.
    review_problem: Option<String>,
    generation: u64,
    request: Option<GroupRequest>,
    groups: Option<ReviewGroups>,
    error: Option<PluginGroupError>,
    /// Whether the workspace explicitly suspended grouping because the active
    /// source has no review to organize. This is a state of the review, not of
    /// the plugin, so it is cleared when a review is described again.
    suspended: bool,
}

impl GroupState {
    /// Removes the provider and everything it supplied.
    ///
    /// The open review's description outlives a plugin load: approving a
    /// provider later must compute from the review that is already open. The
    /// generation counter stays monotonic so a late result from an earlier
    /// load can never match a newer one.
    pub(crate) fn clear(&mut self) {
        self.provider = None;
        self.request = None;
        self.groups = None;
        self.error = None;
        self.suspended = false;
    }

    /// Declares the provider for the plugin currently loading.
    ///
    /// Only state is recorded: a host function may not re-enter the engine.
    pub(crate) fn register_provider(
        &mut self,
        id: &str,
        title: &str,
        session: u64,
    ) -> Result<u64, String> {
        let id = id.trim();
        if id.is_empty()
            || id.len() > MAX_PROVIDER_ID
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
            || !id
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        {
            return Err(format!(
                "a grouping provider id must be at most {MAX_PROVIDER_ID} lowercase letters, \
                 digits, `.`, `-` or `_`, and start with a letter or digit; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_PROVIDER_TITLE {
            return Err(format!(
                "a grouping provider needs a title of at most {MAX_PROVIDER_TITLE} characters"
            ));
        }
        if self.provider.is_some() {
            return Err(format!(
                "a plugin may declare at most one grouping provider; `{id}` is already declared"
            ));
        }
        self.provider = Some(GroupingProviderContribution {
            id: id.to_owned(),
            title: title.to_owned(),
        });
        self.rebuild();
        Ok(session)
    }

    /// Starts a new review context and returns its generation.
    pub(crate) fn begin_review(&mut self, context: GroupContext) -> u64 {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.context = Some(context);
        self.review_problem = None;
        self.request = None;
        self.groups = None;
        self.error = None;
        self.suspended = false;
        self.rebuild();
        self.generation
    }

    /// Suspends grouping until a source supplies a review.
    ///
    /// The registered provider stays, but the previous review's request,
    /// groups, refusal, and generation are discarded: a group from another
    /// source may not stay live, and its late result can never match.
    pub(crate) fn suspend_review(&mut self) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.context = None;
        self.review_problem = None;
        self.request = None;
        self.groups = None;
        self.error = None;
        self.suspended = true;
    }

    /// Records that the review itself could not be described to a provider.
    pub(crate) fn fail_review(&mut self, message: String) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.context = None;
        self.review_problem = Some(message);
        self.request = None;
        self.groups = None;
        self.error = None;
        self.suspended = false;
    }

    /// Rebuilds the request from the provider and the current review, if both
    /// exist. The request stays absent until a provider is registered, so a
    /// grouping surface reports "nothing to group yet" rather than computing
    /// without a provider.
    fn rebuild(&mut self) {
        self.request = None;
        let (Some(provider), Some(context)) = (self.provider.as_ref(), self.context.as_ref())
        else {
            return;
        };
        self.request = Some(GroupRequest {
            generation: self.generation,
            provider: provider.id.clone(),
            context: context.clone(),
        });
    }

    /// The registered provider, when there is one.
    pub(crate) fn provider(&self) -> Option<&GroupingProviderContribution> {
        self.provider.as_ref()
    }

    /// The current request, for the grouping surface to answer.
    pub(crate) fn request(&self) -> Option<&GroupRequest> {
        self.request.as_ref()
    }

    /// The groups stored for the current request.
    pub(crate) fn groups_for(&self, request: &GroupRequest) -> Option<&ReviewGroups> {
        if self.request.as_ref().map(|held| held.generation) != Some(request.generation) {
            return None;
        }
        self.groups.as_ref()
    }

    /// Stores validated groups only when they answer the current request.
    pub(crate) fn store_groups(&mut self, generation: u64, groups: ReviewGroups) -> bool {
        let Some(request) = self.request.as_ref() else {
            return false;
        };
        if request.generation != generation {
            return false;
        }
        self.groups = Some(groups);
        self.error = None;
        true
    }

    /// Records a failure worth showing in the outline and the plugin region.
    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        self.groups = None;
        self.error = Some(PluginGroupError::new(message));
    }

    /// What the review outline should show.
    pub(crate) fn state(&self, plugin_loaded: bool) -> GroupingState {
        let Some(provider) = self.provider.as_ref() else {
            return GroupingState::Unavailable;
        };
        if !plugin_loaded {
            return GroupingState::Unavailable;
        }
        let provider_id = provider.id.clone();
        if let Some(error) = self.error.as_ref() {
            return GroupingState::Failed {
                provider: Some(provider_id),
                message: error.message.clone(),
            };
        }
        if let Some(problem) = self.review_problem.as_ref() {
            return GroupingState::Failed {
                provider: Some(provider_id),
                message: problem.clone(),
            };
        }
        if self.request.is_none() {
            // A provider with no request has either been suspended because the
            // active source has no review to organize, or is waiting for the
            // review's request to be built. Only the second is loading.
            if self.suspended || self.context.is_none() {
                return GroupingState::Suspended {
                    provider: provider_id,
                };
            }
            return GroupingState::Loading {
                provider: provider_id,
            };
        }
        match self.groups.as_ref() {
            Some(groups) if groups.is_empty() => GroupingState::Empty {
                provider: provider_id,
            },
            Some(groups) => GroupingState::Ready {
                provider: provider_id,
                groups: groups.clone(),
            },
            None => GroupingState::Loading {
                provider: provider_id,
            },
        }
    }
}

/// Validates one plugin group result against the request it answers.
///
/// Every accepted field is checked against its bound and every reference is
/// resolved against the review that was supplied, so a plugin cannot return an
/// unbounded value, a group that names another review, or a reference that
/// would land on content the provider never saw.
pub(crate) fn validate_groups(
    value: &ComponentDataValue,
    request: &GroupRequest,
) -> Result<ReviewGroups, String> {
    let ComponentDataValue::Object(fields) = value else {
        return Err(format!(
            "the review-group result must be an object, got {}",
            describe_data(value)
        ));
    };
    let allowed = BTreeSet::from(["schema", "request", "groups"]);
    for (name, _) in fields {
        if !allowed.contains(name.as_str()) {
            return Err(format!(
                "the review-group result has unknown field `{name}`"
            ));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| format!("the review-group result is missing `{name}`"))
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
    if schema != GROUPS_SCHEMA {
        return Err(format!(
            "the review-group result schema is `{schema}`, expected `{GROUPS_SCHEMA}`"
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
                "`request` must be a whole review generation, got {}",
                describe_data(other)
            ));
        }
    };
    if request_id != request.generation {
        return Err(format!(
            "the review groups answer generation {request_id}, but generation {} is current",
            request.generation
        ));
    }

    let groups = match field("groups")? {
        ComponentDataValue::Array(groups) => groups,
        other => {
            return Err(format!(
                "`groups` must be an array, got {}",
                describe_data(other)
            ));
        }
    };
    if groups.len() > MAX_GROUPS {
        return Err(format!(
            "`groups` carries {} groups; at most {MAX_GROUPS} are accepted",
            groups.len()
        ));
    }

    let context = request.context();
    let mut validated = Vec::with_capacity(groups.len());
    let mut seen = BTreeSet::new();
    for (index, group) in groups.iter().enumerate() {
        let ComponentDataValue::Object(fields) = group else {
            return Err(format!(
                "group {index} must be an object, got {}",
                describe_data(group)
            ));
        };
        let allowed = BTreeSet::from(["id", "title", "explanation", "references"]);
        for (name, _) in fields {
            if !allowed.contains(name.as_str()) {
                return Err(format!("group {index} has unknown field `{name}`"));
            }
        }
        let field = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
                .ok_or_else(|| format!("group {index} is missing `{name}`"))
        };

        let id = bounded_string(field("id")?, &format!("group {index} id"), MAX_GROUP_ID)?;
        if !is_group_id(&id) {
            return Err(format!(
                "group {index} id `{id}` must be lowercase letters, digits, `.`, `-` or `_`, \
                 and start with a letter or digit"
            ));
        }
        if !seen.insert(id.clone()) {
            return Err(format!("group `{id}` is declared twice"));
        }
        let title = bounded_string(
            field("title")?,
            &format!("group `{id}` title"),
            MAX_GROUP_TITLE,
        )?;
        if title.trim().is_empty() {
            return Err(format!("group `{id}` needs a title"));
        }
        let explanation = fields
            .iter()
            .find(|(name, _)| name == "explanation")
            .map(|(_, value)| {
                bounded_string(
                    value,
                    &format!("group `{id}` explanation"),
                    MAX_GROUP_EXPLANATION,
                )
            })
            .transpose()?;
        if explanation
            .as_deref()
            .is_some_and(|text| text.trim().is_empty())
        {
            return Err(format!("group `{id}` has an empty explanation"));
        }

        let references = match field("references")? {
            ComponentDataValue::Array(references) => references,
            other => {
                return Err(format!(
                    "group `{id}` `references` must be an array, got {}",
                    describe_data(other)
                ));
            }
        };
        if references.is_empty() {
            return Err(format!("group `{id}` needs at least one reference"));
        }
        if references.len() > MAX_REFERENCES {
            return Err(format!(
                "group `{id}` carries {} references; at most {MAX_REFERENCES} are accepted",
                references.len()
            ));
        }
        let mut resolved = Vec::with_capacity(references.len());
        for (position, reference) in references.iter().enumerate() {
            resolved.push(validate_reference(reference, context, &id, position)?);
        }
        let mut group = ReviewGroup::new(GroupId::new(id), title, resolved);
        if let Some(explanation) = explanation {
            group = group.with_explanation(explanation);
        }
        validated.push(group);
    }

    Ok(ReviewGroups::new(validated))
}

fn validate_reference(
    value: &ComponentDataValue,
    context: &GroupContext,
    group: &str,
    position: usize,
) -> Result<GroupReference, String> {
    let ComponentDataValue::Object(fields) = value else {
        return Err(format!(
            "group `{group}` reference {position} must be an object, got {}",
            describe_data(value)
        ));
    };
    let allowed = BTreeSet::from(["comparison", "original", "modified", "files"]);
    for (name, _) in fields {
        if !allowed.contains(name.as_str()) {
            return Err(format!(
                "group `{group}` reference {position} has unknown field `{name}`"
            ));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| format!("group `{group}` reference {position} is missing `{name}`"))
    };
    let name = |field_name: &str| -> Result<String, String> {
        let value = bounded_string(
            field(field_name)?,
            &format!("group `{group}` reference {position} `{field_name}`"),
            MAX_REVIEW_ID,
        )?;
        if value.is_empty() {
            return Err(format!(
                "group `{group}` reference {position} has an empty `{field_name}`"
            ));
        }
        Ok(value)
    };
    let comparison_id = name("comparison")?;
    let original = name("original")?;
    let modified = name("modified")?;

    let Some(described) = context.comparison(&comparison_id) else {
        return Err(format!(
            "group `{group}` references comparison `{comparison_id}`, \
             which is not part of this review"
        ));
    };
    if described.original != original || described.modified != modified {
        return Err(format!(
            "group `{group}` references comparison `{comparison_id}` as `{original}` → \
             `{modified}`, but this review pairs `{}` → `{}`",
            described.original, described.modified
        ));
    }

    let files = match field("files")? {
        ComponentDataValue::Array(files) => files,
        other => {
            return Err(format!(
                "group `{group}` reference {position} `files` must be an array, got {}",
                describe_data(other)
            ));
        }
    };
    if files.len() > MAX_REFERENCE_FILES {
        return Err(format!(
            "group `{group}` reference {position} carries {} files; at most \
             {MAX_REFERENCE_FILES} are accepted",
            files.len()
        ));
    }
    let mut selected = Vec::with_capacity(files.len());
    for file in files {
        let file = bounded_string(
            file,
            &format!("group `{group}` reference {position} file"),
            MAX_REVIEW_ID,
        )?;
        if described.file(&file).is_none() {
            return Err(format!(
                "group `{group}` references file `{file}`, which is not part of comparison \
                 `{comparison_id}`"
            ));
        }
        selected.push(FileId::new(file));
    }

    Ok(GroupReference::new(
        ComparisonId::new(comparison_id),
        SnapshotId::new(original),
        SnapshotId::new(modified),
        selected,
    ))
}

fn is_group_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_GROUP_ID
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        && id
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
}

fn bounded_string(value: &ComponentDataValue, name: &str, max: usize) -> Result<String, String> {
    let ComponentDataValue::String(text) = value else {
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

fn describe_data(value: &ComponentDataValue) -> &'static str {
    match value {
        ComponentDataValue::Null => "null",
        ComponentDataValue::Boolean(_) => "a boolean",
        ComponentDataValue::Number(_) => "a number",
        ComponentDataValue::String(_) => "a string",
        ComponentDataValue::Array(_) => "an array",
        ComponentDataValue::Object(_) => "an object",
    }
}

/// The host function a plugin calls to declare its grouping provider.
pub(crate) fn register_provider(
    bridge: &Rc<RefCell<BridgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let session = bridge
        .borrow_mut()
        .register_group_provider(id, title)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

/// The contract version this boundary carries, for the component signature.
pub(crate) const CONTRACT: u32 = REVIEW_GROUP_CONTRACT_VERSION;
