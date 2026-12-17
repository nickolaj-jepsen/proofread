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

pub const GROUPING_HOST_FUNCTION: &str = "register_grouping_provider";

pub const GROUPING_COMPONENT: &str = "GroupingSurface";

pub const GROUPS_SCHEMA: &str = "proofread.review-groups/1";

const MAX_CONTEXT_COMPARISONS: usize = 256;

const MAX_CONTEXT_FILES: usize = 512;

const MAX_REVIEW_ID: usize = 256;

const MAX_PROVIDER_ID: usize = 64;

const MAX_PROVIDER_TITLE: usize = 64;

const MAX_GROUPS: usize = 8;

const MAX_GROUP_ID: usize = 64;

const MAX_GROUP_TITLE: usize = 80;

const MAX_GROUP_EXPLANATION: usize = 400;

const MAX_REFERENCES: usize = 8;

const MAX_REFERENCE_FILES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupingProviderContribution {
    id: String,
    title: String,
}

impl GroupingProviderContribution {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }
}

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

    pub fn message(&self) -> &str {
        &self.message
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GroupingState {
    Unavailable,
    Suspended {
        provider: String,
    },
    Loading {
        provider: String,
    },
    Empty {
        provider: String,
    },
    Ready {
        provider: String,
        groups: ReviewGroups,
    },
    Failed {
        provider: Option<String>,
        message: String,
    },
}

impl GroupingState {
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

    pub fn groups(&self) -> Option<&ReviewGroups> {
        match self {
            Self::Ready { groups, .. } => Some(groups),
            _ => None,
        }
    }

    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Failed { message, .. } => Some(message),
            _ => None,
        }
    }

    pub fn is_available(&self) -> bool {
        !matches!(self, Self::Unavailable)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GroupFile {
    id: String,
    path: String,
    status: &'static str,
}

impl GroupFile {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn status(&self) -> &'static str {
        self.status
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GroupComparison {
    id: String,
    original: String,
    modified: String,
    files: Vec<GroupFile>,
}

impl GroupComparison {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn original(&self) -> &str {
        &self.original
    }

    pub(crate) fn modified(&self) -> &str {
        &self.modified
    }

    pub(crate) fn files(&self) -> &[GroupFile] {
        &self.files
    }

    fn file(&self, id: &str) -> Option<&GroupFile> {
        self.files.iter().find(|file| file.id == id)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GroupContext {
    source: String,
    comparisons: Vec<GroupComparison>,
}

impl GroupContext {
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

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn comparisons(&self) -> &[GroupComparison] {
        &self.comparisons
    }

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

#[derive(Clone, Debug)]
pub(crate) struct GroupRequest {
    generation: u64,
    provider: String,
    context: GroupContext,
}

impl GroupRequest {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn provider(&self) -> &str {
        &self.provider
    }

    pub(crate) fn context(&self) -> &GroupContext {
        &self.context
    }
}

#[derive(Default)]
pub(crate) struct GroupState {
    provider: Option<GroupingProviderContribution>,
    context: Option<GroupContext>,
    review_problem: Option<String>,
    generation: u64,
    request: Option<GroupRequest>,
    groups: Option<ReviewGroups>,
    error: Option<PluginGroupError>,
    suspended: bool,
}

impl GroupState {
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

    pub(crate) fn suspend_review(&mut self) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.context = None;
        self.review_problem = None;
        self.request = None;
        self.groups = None;
        self.error = None;
        self.suspended = true;
    }

    pub(crate) fn fail_review(&mut self, message: String) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.context = None;
        self.review_problem = Some(message);
        self.request = None;
        self.groups = None;
        self.error = None;
        self.suspended = false;
    }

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

    pub(crate) fn provider(&self) -> Option<&GroupingProviderContribution> {
        self.provider.as_ref()
    }

    pub(crate) fn request(&self) -> Option<&GroupRequest> {
        self.request.as_ref()
    }

    pub(crate) fn groups_for(&self, request: &GroupRequest) -> Option<&ReviewGroups> {
        if self.request.as_ref().map(|held| held.generation) != Some(request.generation) {
            return None;
        }
        self.groups.as_ref()
    }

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

    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        self.groups = None;
        self.error = Some(PluginGroupError::new(message));
    }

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

pub(crate) const CONTRACT: u32 = REVIEW_GROUP_CONTRACT_VERSION;
