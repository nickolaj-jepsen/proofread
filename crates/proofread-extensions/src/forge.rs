//! The host/plugin forge bridge: the provider a plugin contributes, the review
//! request the host makes, and the common review data a plugin supplies.
//!
//! The forge family is separate from comparison tools and grouping providers:
//! its own contribution contract, its own request/result state, its own native
//! component, and its own validated result schema. Nothing here is an untyped
//! bag of contributions.
//!
//! # Ownership
//!
//! A provider belongs to one plugin load through the load token returned by
//! [`REGISTER_PROVIDER_FUNCTION`]. A review request belongs to one provider and
//! one generation, and a supplied result is accepted only when it echoes that
//! generation and names the same provider. Unloading the plugin, loading
//! another one, or requesting again discards what the previous owner supplied,
//! so a late result cannot be rebound to a newer request.
//!
//! # Boundary
//!
//! The result is versioned plain data. It carries review metadata, explicit
//! snapshot pairs, and each file side as an approved media type, schema, and
//! byte array. Every field is validated against a fixed bound, unknown fields
//! are refused, and provider-specific identifiers are translated here into the
//! review model's stable identities. The review core and the application shell
//! therefore see no forge-specific objects.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{App, Global};
use gpui_shell::ComponentDataValue;
use proofread_forge_protocol::{
    MAX_PATH, MAX_REVISION_ID, MAX_REVISION_NAME, Value, as_array, as_object, as_string, describe,
    field, identity, is_identity, only, optional, text,
};
use proofread_review::{
    ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, PinnedRevision, Review,
    ReviewId, ReviewMetadata, ReviewRevision, ReviewSet, ReviewSource, ReviewSourceId, SideFacts,
    Snapshot, SnapshotId, SourceProvenance, Submission, Verdict,
};

mod commits;
mod discussion;
mod later;
mod plain;
mod revisions;
mod submission;
mod waiting;

pub use commits::ForgeCommits;
pub use discussion::{ForgeThreads, ForgeWrite, PreparedReply, ReplyRefusal};
pub use proofread_forge_protocol::{
    CommitList, ForgeCommit, ForgeRevisions, MAX_COMMITS, MAX_WAITING, WaitingList, WaitingReview,
    WrittenComment,
};
pub use revisions::{ForgeUpdate, RevisionCheck};
pub use submission::{
    ForgeSubmission, PreparedSubmission, ReviewMoved, SentFinding, SentReview, SubmissionAttempt,
    SubmitRefusal,
};
pub use waiting::{ForgeWaiting, WaitingRead};

use crate::accounts::{AccountStore, Secret};
use crate::exchange::{self, BodyUse, ProviderRequest, ProviderResponse};
pub(crate) use discussion::SendJob;

/// The function a plugin calls from its view's `init` to declare its forge
/// provider. It returns the load-session token the plugin passes to
/// [`COMPONENT`].
pub const REGISTER_PROVIDER_FUNCTION: &str = "register_forge_provider";

/// The function a bundled plugin with no view of its own calls from `init`, so
/// the slot draws no band for it. It has no effect for any other plugin.
pub const DECLARE_HEADLESS_FUNCTION: &str = "declare_headless";

/// The native component a plugin constructs with its review callback.
pub const COMPONENT: &str = "ForgeReviews";

/// The schema string a supplied review set must carry.
///
/// Version 2 carries approved content as canonical base64 strings with an
/// explicit `encoding` discriminator beside them, instead of one plain number
/// per byte. The earlier shape spent the runtime's whole return envelope on the
/// first few kilobytes; the script runtime marshals a returned value node by
/// node and counts every array element.
///
/// A file may also carry an `original_path` — the path a renamed file had on
/// its original side. Without it both sides are the same path.
pub const RESULT_SCHEMA: &str = "proofread.forge-reviews/2";

/// The most forge providers one plugin load may declare.
const MAX_PROVIDERS: usize = 2;

/// The longest provider identity this contract carries.
const MAX_PROVIDER_ID: usize = 64;

/// The longest provider title this contract carries.
const MAX_PROVIDER_TITLE: usize = 64;

/// The most reviews one result may carry.
const MAX_REVIEWS: usize = 16;

/// The longest translated review identity.
const MAX_REVIEW_ID: usize = 160;

/// The longest review title this contract carries.
const MAX_REVIEW_TITLE: usize = 120;

/// The longest review context this contract carries.
const MAX_REVIEW_CONTEXT: usize = 200;

/// The most comparisons one review may carry.
const MAX_COMPARISONS: usize = 8;

/// The longest translated comparison identity.
const MAX_COMPARISON_ID: usize = 160;

/// The longest translated snapshot identity.
const MAX_SNAPSHOT_ID: usize = 160;

/// The longest snapshot label a provider may supply.
const MAX_SNAPSHOT_LABEL: usize = 120;

/// The most files one comparison may carry. GitHub's own comparison lists no
/// more than this many, so a provider of that forge reaches the same limit.
const MAX_FILES: usize = 300;

/// The longest note a provider may make on the completeness of a file list.
const MAX_FILES_NOTE: usize = 300;

/// The longest description a review may carry.
const MAX_DESCRIPTION: usize = 8000;

/// The most revisions one review may name.
const MAX_REVISIONS: usize = 6;

const MAX_REVISION_ROLE: usize = 24;

/// The largest file side the host retains from a fetched response; a larger
/// side is described as not loaded with its real size.
const MAX_SIDE_BYTES: usize = 256 * 1024;

/// The media type and schema of fetched bytes that are not text.
const BLOB_MEDIA: &str = "application/octet-stream";
const BLOB_SCHEMA: &str = "forge/blob";

/// The longest media type or schema one side may declare.
const MAX_CONTENT_IDENTITY: usize = 128;

/// The most approved content bytes one result may carry in total.
///
/// The per-side bound keeps one artifact small; this keeps the whole envelope a
/// known cost even when every side is at its own limit. A result over either
/// bound is refused rather than truncated.
///
/// These are the bounds in force, on the decoded content: the boundary checks
/// each side and the shared budget before it allocates, and refuses rather than
/// truncating. Content crosses the runtime as canonical base64 text, so the
/// encoded form spends the runtime's own cumulative string allowance instead of
/// one plain-data node per byte; at this aggregate that is about 699 000
/// characters, inside the runtime's one megabyte. A larger review set would have
/// to change the wire contract, not these figures.
pub(crate) const MAX_RESULT_BYTES: usize = 512 * 1024;

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// The schema of an answer that asks the host to make requests first.
pub(crate) const FETCH_SCHEMA: &str = "proofread.forge-fetch/1";

/// The schema of an answer that says why the provider cannot supply a review.
pub(crate) const FAILURE_SCHEMA: &str = "proofread.forge-failure/1";

/// The longest failure message a provider may supply.
const MAX_FAILURE_MESSAGE: usize = 600;

/// What a forge provider can do. A provider declares the operations it
/// supports; the host never asks for one it did not declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeCapability {
    /// Supply the reviews of a source the reviewer browses.
    List,
    /// Open one review from an address the reviewer typed.
    Open,
    /// Supply the existing discussion of an opened review: its threads, and
    /// the conversation around them. Read-only.
    Threads,
    /// Prepare a reply to one thread of an opened review. The host shows the
    /// prepared request to the reviewer and sends it only once they confirm.
    Reply,
    /// Say where an opened review is now: its base and head. Read-only.
    Revisions,
    /// List the individual commits of an opened review, at the revisions the
    /// review is pinned to. Read-only.
    Commits,
    /// Prepare the review the reviewer submits: the selected findings, a
    /// summary and a verdict. The host shows the prepared request to the
    /// reviewer and sends it only once they confirm. A provider that declares
    /// this also declares which verdicts it supports.
    Submit,
}

impl ForgeCapability {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "list" => Some(Self::List),
            "open" => Some(Self::Open),
            "threads" => Some(Self::Threads),
            "reply" => Some(Self::Reply),
            "revisions" => Some(Self::Revisions),
            "commits" => Some(Self::Commits),
            "submit" => Some(Self::Submit),
            _ => None,
        }
    }
}

/// Everything a plugin may declare about one provider besides its identity.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProviderOptions {
    pub(crate) operations: Option<Vec<ForgeCapability>>,
    /// The verdicts a provider that submits reviews supports.
    pub(crate) verdicts: Vec<Verdict>,
    pub(crate) hosts: Vec<String>,
    pub(crate) api_base: Option<String>,
    /// Whether the provider's `list` is a source the reviewer browses; `false`
    /// when it lists only for a repository.
    pub(crate) source: Option<bool>,
}

impl ProviderOptions {
    /// Reads the optional options object of `register_forge_provider`.
    pub(crate) fn from_host_value(value: &gpui_shell::HostValue) -> Result<Self, String> {
        let Some(fields) = value.as_object() else {
            return Err("the provider options must be an object".to_owned());
        };
        let mut options = Self::default();
        for (name, value) in fields {
            match name.as_str() {
                "operations" => {
                    let names = strings(value, "operations")?;
                    let mut operations = Vec::new();
                    for name in names {
                        operations.push(ForgeCapability::parse(&name).ok_or_else(|| {
                            format!("unknown forge operation `{name}`; expected `list`, `open`, `threads`, `reply`, `revisions`, `commits` or `submit`")
                        })?);
                    }
                    options.operations = Some(operations);
                }
                "verdicts" => {
                    for name in strings(value, "verdicts")? {
                        let verdict = Verdict::from_token(&name).ok_or_else(|| {
                            format!(
                                "unknown verdict `{name}`; expected `comment`, `approve` or \
                                 `request-changes`"
                            )
                        })?;
                        if !options.verdicts.contains(&verdict) {
                            options.verdicts.push(verdict);
                        }
                    }
                }
                "hosts" => {
                    options.hosts = strings(value, "hosts")?
                        .into_iter()
                        .map(|host| host.to_ascii_lowercase())
                        .collect();
                }
                "api" => {
                    let Some(api) = value.as_str() else {
                        return Err("`api` must be a string".to_owned());
                    };
                    options.api_base = Some(api.to_owned());
                }
                "source" => {
                    let Some(source) = value.as_bool() else {
                        return Err("`source` must be true or false".to_owned());
                    };
                    options.source = Some(source);
                }
                other => return Err(format!("unknown provider option `{other}`")),
            }
        }
        Ok(options)
    }
}

fn strings(value: &gpui_shell::HostValue, name: &str) -> Result<Vec<String>, String> {
    let Some(items) = value.as_array() else {
        return Err(format!("`{name}` must be an array of strings"));
    };
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("`{name}` must be an array of strings"))
        })
        .collect()
}

/// One forge provider a plugin declared while loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeProviderContribution {
    id: String,
    title: String,
    /// The plugin that declared this provider.
    plugin: String,
    /// The load session of that plugin's load, which its surface must echo.
    session: u64,
    operations: Vec<ForgeCapability>,
    verdicts: Vec<Verdict>,
    hosts: Vec<String>,
    api_base: Option<String>,
    source: bool,
}

impl ForgeProviderContribution {
    /// The provider's stable identity within its plugin.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The title the source selector shows.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The plugin that owns this provider.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Whether the provider declared this operation.
    pub fn supports(&self, capability: ForgeCapability) -> bool {
        self.operations.contains(&capability)
    }

    /// Whether the provider's `list` is a source the reviewer browses. A
    /// provider that lists only the reviews waiting in a repository is not.
    pub fn is_source(&self) -> bool {
        self.supports(ForgeCapability::List) && self.source
    }

    /// The verdicts the provider supports when it submits a review; none when
    /// it does not submit.
    pub fn verdicts(&self) -> &[Verdict] {
        if self.supports(ForgeCapability::Submit) {
            &self.verdicts
        } else {
            &[]
        }
    }

    /// The web addresses' hosts this provider opens reviews from.
    pub fn hosts(&self) -> &[String] {
        &self.hosts
    }
}

/// What a forge request asks the provider to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ForgeOperation {
    /// Supply the reviews of the source.
    List,
    /// Supply the reviews of one repository whose review is requested from the
    /// connected account (`list`, asked for a `repository`).
    Waiting { repository: String },
    /// Open the review the reviewer's address names.
    ///
    /// With `pinned`, the reviewer already read this review at those revisions
    /// and asks for the review as it stood there, not as it stands now.
    Open {
        url: String,
        pinned: Option<PinnedRevisions>,
    },
    /// Supply the discussion of the review `url` names.
    Threads { url: String, review: ReviewId },
    /// Prepare a reply with `text` to the thread whose first comment is
    /// `root`, in the review `url` names.
    Reply {
        url: String,
        root: String,
        text: String,
    },
    /// Read the comment the forge created from an accepted reply.
    Written { url: String, root: String },
    /// Say where the review `url` names is now.
    Revisions { url: String },
    /// List the commits of the review `url` names at the revisions it is
    /// pinned to (`pinned` is absent only when the review names none).
    Commits {
        url: String,
        pinned: Option<PinnedRevisions>,
    },
    /// Prepare the submission of selected findings and a verdict to the review
    /// `url` names.
    Submit { url: String, submission: Submission },
    /// Read the review the forge created from an accepted submission.
    Submitted { url: String },
}

/// The base and head revision identities an opened review must be read at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedRevisions {
    base: String,
    head: String,
}

impl PinnedRevisions {
    /// The revisions, or nothing when either is not an identity this contract
    /// carries.
    pub fn new(base: &str, head: &str) -> Option<Self> {
        (is_identity(base)
            && is_identity(head)
            && base.len() <= MAX_REVISION_ID
            && head.len() <= MAX_REVISION_ID)
            .then(|| Self {
                base: base.to_owned(),
                head: head.to_owned(),
            })
    }
}

/// Why a request ended without reviews, in terms a reviewer acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeFailureKind {
    /// The forge will not show this without an account the reviewer connects.
    AccountRequired,
    /// The forge refused the connected account.
    AccountRejected,
    /// The forge has no such review.
    NotFound,
    /// The forge could not be reached, or answered with a server error.
    Unreachable,
    /// The review cannot be opened in full because it is too large: it has more
    /// files than a review can carry (or than the forge lists), or the forge's
    /// comparison of it, with the text of every change, is larger than can be
    /// read in one go. The provider's message says which, and gives the limit
    /// and the file count when it is the files.
    TooLarge,
    /// Anything else, with the provider's or the host's own message.
    Other,
}

impl ForgeFailureKind {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "account-required" => Some(Self::AccountRequired),
            "account-rejected" => Some(Self::AccountRejected),
            "not-found" => Some(Self::NotFound),
            "unavailable" => Some(Self::Unreachable),
            "too-large" => Some(Self::TooLarge),
            "failed" => Some(Self::Other),
            _ => None,
        }
    }
}

/// A request's failure: its kind and the message that explains it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeFailure {
    kind: ForgeFailureKind,
    message: String,
}

impl ForgeFailure {
    /// A failure with no more specific kind.
    pub(crate) fn other(message: impl Into<String>) -> Self {
        Self::new(ForgeFailureKind::Other, message)
    }

    fn new(kind: ForgeFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// What kind of failure this is.
    pub fn kind(&self) -> ForgeFailureKind {
        self.kind
    }

    /// The explanation, from the provider or the host.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// The review request the currently selected forge provider answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForgeRequest {
    generation: u64,
    plugin: String,
    provider: String,
    title: String,
    operation: ForgeOperation,
}

impl ForgeRequest {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn provider(&self) -> &str {
        &self.provider
    }
}

/// What the plugin's forge component should do for this materialization.
pub(crate) enum ForgeStep {
    /// This provider belongs to a load that is no longer current.
    Stale,
    /// The provider is declared, but its source is not selected.
    Idle,
    /// The selected source's reviews are being requested, or the host is
    /// making the requests the provider asked for.
    Pending,
    /// The previous request failed with this message.
    Error(String),
    /// The request was answered and the reviews are already displayed.
    Ready,
    /// The host must ask the plugin for the selected source's reviews.
    Compute(ForgeRequest),
}

/// The requests the host must now make on a provider's behalf.
pub(crate) struct FetchJob {
    pub(crate) generation: u64,
    pub(crate) base: String,
    pub(crate) token: Option<Secret>,
    pub(crate) requests: Vec<ProviderRequest>,
}

/// What a provider's answer means.
#[derive(Debug)]
pub(crate) enum Answer {
    Reviews(ReviewSet),
    Fetch(Vec<ProviderRequest>),
    Failure(ForgeFailure),
    /// The discussion of an opened review.
    Threads(proofread_review::ThreadSet),
    /// One write the provider prepared, for the reviewer to confirm.
    Prepared(discussion::PreparedWrite),
    /// The comment the forge created from an accepted reply.
    Comment(proofread_review::ThreadComment),
    /// Where an opened review is now.
    Revisions(ForgeRevisions),
    /// The commits of an opened review.
    Commits(CommitList),
    /// The reviews waiting for the reviewer in one repository.
    Waiting(WaitingList),
    /// The review the forge created from an accepted submission.
    Submitted(proofread_forge_protocol::CreatedReview),
}

/// Everything the forge bridge owns, in one place.
#[derive(Default)]
pub(crate) struct ForgeState {
    /// The plugin whose load is in progress, with its session token.
    loading: Option<(String, u64)>,
    /// Every loaded plugin's providers, each owned by the plugin that declared
    /// it and bound to that plugin's load session.
    providers: Vec<ForgeProviderContribution>,
    /// Plugins that asked not to be drawn in the plugin slot.
    headless: std::collections::BTreeSet<String>,
    selected: Option<String>,
    generation: u64,
    request: Option<ForgeRequest>,
    reviews: Option<ReviewSet>,
    failure: Option<ForgeFailure>,
    /// What the host fetched for the current request so far.
    responses: Vec<ProviderResponse>,
    round: u32,
    fetching: bool,
    /// The address the reviewer last asked a provider to open.
    last_open: Option<(String, ForgeOperation)>,
    accounts: Option<AccountStore>,
    api_overrides: BTreeMap<String, String>,
    /// The discussion of the opened review, and the request that reads it.
    threads: Option<ForgeThreads>,
    threads_job: Option<discussion::Job>,
    /// The commits of the opened review, read when the reviewer first asks for
    /// them, and the request that reads them.
    commits: Option<ForgeCommits>,
    commits_job: Option<discussion::Job>,
    /// The reviews waiting for the reviewer in the open repository, and the
    /// request that reads them. They belong to the repository, not to a review,
    /// so opening or leaving a review does not end the read.
    waiting: Option<waiting::WaitingRead>,
    waiting_job: Option<discussion::Job>,
    /// The reply being prepared, confirmed or sent, and the request for it.
    write: Option<ForgeWrite>,
    write_job: Option<discussion::Job>,
    discussion_revision: u64,
    /// The last look at where the opened review is now, and the request for it.
    revision_check: Option<RevisionCheck>,
    revisions_job: Option<discussion::Job>,
    /// A newer revision being read to replace the opened review, and what has
    /// been read of it.
    update_state: Option<ForgeUpdate>,
    update_job: Option<discussion::Job>,
    staged: Option<revisions::Staged>,
    /// The files of the opened review whose content is being read because the
    /// reviewer opened them, and the ones that could not be read.
    file_reads: Vec<later::FileRead>,
    file_problems: BTreeMap<(String, String), String>,
    /// The review being submitted, and the request that works on it.
    submit: submission::SubmitState,
}

impl ForgeState {
    /// Tells the bridge where accounts are kept and which API addresses the
    /// host overrides.
    pub(crate) fn configure(
        &mut self,
        accounts: AccountStore,
        api_overrides: BTreeMap<String, String>,
    ) {
        self.accounts = Some(accounts);
        self.api_overrides = api_overrides;
    }

    /// Starts a plugin load and returns its session token.
    ///
    /// Plugins compose: another plugin's providers stay in place, and each load
    /// gets its own token.
    pub(crate) fn begin_load(&mut self, plugin: &str) -> u64 {
        let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        self.loading = Some((plugin.to_owned(), session));
        session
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
        self.unload(plugin);
        self.loading = None;
    }

    /// Removes one plugin's providers and everything that belonged to them,
    /// leaving every other loaded plugin untouched.
    pub(crate) fn unload(&mut self, plugin: &str) {
        let selected_owner = self
            .selected
            .as_deref()
            .and_then(|selected| self.provider(selected))
            .map(|entry| entry.plugin.as_str());
        let owned_selection = selected_owner == Some(plugin);
        if self.waiting.as_ref().is_some_and(|read| {
            self.provider(&read.provider)
                .is_some_and(|entry| entry.plugin == plugin)
        }) {
            self.forget_waiting();
        }
        self.providers.retain(|entry| entry.plugin != plugin);
        self.headless.remove(plugin);
        if owned_selection {
            self.selected = None;
            self.request = None;
            self.reviews = None;
            self.failure = None;
            self.responses.clear();
            self.round = 0;
            self.fetching = false;
            self.forget_discussion();
        }
    }

    /// Records that the plugin currently loading draws nothing of its own.
    pub(crate) fn declare_headless(&mut self) -> Result<(), String> {
        let Some((plugin, _)) = self.loading.clone() else {
            return Err("declare_headless is only available while a plugin is loading".to_owned());
        };
        self.headless.insert(plugin);
        Ok(())
    }

    /// Whether the plugin asked not to be drawn in the slot.
    pub(crate) fn is_headless(&self, plugin: &str) -> bool {
        self.headless.contains(plugin)
    }

    /// Declares one forge provider for the plugin currently loading.
    pub(crate) fn register_provider(
        &mut self,
        id: &str,
        title: &str,
        options: ProviderOptions,
    ) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{REGISTER_PROVIDER_FUNCTION} is only available while a plugin is loading"
            ));
        };
        let id = id.trim();
        if id.is_empty() || id.len() > MAX_PROVIDER_ID || !is_identity(id) {
            return Err(format!(
                "a forge provider id must be at most {MAX_PROVIDER_ID} letters, digits, \
                 `.`, `-`, `_`, `:`, `@` or `/`; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty()
            || title.chars().count() > MAX_PROVIDER_TITLE
            || title.chars().any(char::is_control)
        {
            return Err(format!(
                "a forge provider needs a title of at most {MAX_PROVIDER_TITLE} printable \
                 characters"
            ));
        }
        if options
            .operations
            .as_ref()
            .is_some_and(|operations| operations.contains(&ForgeCapability::Submit))
            && options.verdicts.is_empty()
        {
            return Err(
                "a provider that declares `submit` must also declare the `verdicts` it \
                 supports"
                    .to_owned(),
            );
        }
        if let Some(api) = &options.api_base
            && !(api.starts_with("https://")
                && api.len() <= 200
                && !api.contains(char::is_whitespace))
        {
            return Err("a provider's declared `api` must be an https:// address".to_owned());
        }
        if options.hosts.len() > 4
            || options.hosts.iter().any(|host| {
                host.is_empty()
                    || host.len() > 100
                    || !host
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-'))
            })
        {
            return Err("`hosts` must be at most 4 plain host names".to_owned());
        }
        if self
            .providers
            .iter()
            .filter(|provider| provider.plugin == plugin)
            .count()
            >= MAX_PROVIDERS
        {
            return Err(format!(
                "a plugin may declare at most {MAX_PROVIDERS} forge providers"
            ));
        }
        if let Some(existing) = self.providers.iter().find(|provider| provider.id == id) {
            return Err(if existing.plugin == plugin {
                format!("forge provider `{id}` is already declared")
            } else {
                format!(
                    "forge provider `{id}` is already provided by `{}`; unload it before \
                     loading `{plugin}`",
                    existing.plugin
                )
            });
        }
        self.providers.push(ForgeProviderContribution {
            id: id.to_owned(),
            title: title.to_owned(),
            plugin,
            session,
            operations: options
                .operations
                .unwrap_or_else(|| vec![ForgeCapability::List]),
            verdicts: options.verdicts,
            hosts: options.hosts,
            api_base: options.api_base,
            source: options.source.unwrap_or(true),
        });
        Ok(session)
    }

    /// What the loaded plugins declared, in declaration order.
    pub(crate) fn providers(&self) -> &[ForgeProviderContribution] {
        &self.providers
    }

    /// The session token of the load that declared one provider.
    #[cfg(test)]
    pub(crate) fn session_of(&self, provider: &str) -> u64 {
        self.provider(provider).map_or(0, |entry| entry.session)
    }

    fn provider(&self, id: &str) -> Option<&ForgeProviderContribution> {
        self.providers.iter().find(|entry| entry.id == id)
    }

    /// The source currently selected for review requests.
    pub(crate) fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Starts a request for a provider's own listing of reviews.
    ///
    /// A provider this load did not declare, or one that did not declare the
    /// operation, is refused: selecting a source cannot invent a contribution.
    pub(crate) fn request_reviews(&mut self, provider: &str) -> bool {
        if !self
            .provider(provider)
            .is_some_and(ForgeProviderContribution::is_source)
        {
            return false;
        }
        self.begin_request(provider, ForgeOperation::List)
    }

    /// Starts opening the review `url` names, with the provider that opens
    /// links from its host. Returns that provider's id.
    pub(crate) fn request_open(&mut self, url: &str) -> Result<String, String> {
        self.request_open_at(url, None)
    }

    /// Starts opening the review `url` names at the revisions the reviewer
    /// already read it at, when there are any.
    pub(crate) fn request_open_at(
        &mut self,
        url: &str,
        pinned: Option<PinnedRevisions>,
    ) -> Result<String, String> {
        let parsed = reqwest::Url::parse(url.trim()).ok().filter(|parsed| {
            matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
        });
        let Some(parsed) = parsed else {
            return Err(
                "Enter a web address such as https://github.com/owner/repo/pull/1.".to_owned(),
            );
        };
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        let Some(provider) = self
            .providers
            .iter()
            .find(|entry| entry.supports(ForgeCapability::Open) && entry.hosts.contains(&host))
            .map(|entry| entry.id.clone())
        else {
            return Err(format!("No installed provider opens links from {host}."));
        };
        let operation = ForgeOperation::Open {
            url: parsed.to_string(),
            pinned,
        };
        self.last_open = Some((provider.clone(), operation.clone()));
        self.begin_request(&provider, operation);
        Ok(provider)
    }

    /// Asks the same provider to open the same address, at the same revisions,
    /// again.
    pub(crate) fn retry_open(&mut self) -> bool {
        let Some((provider, operation)) = self.last_open.clone() else {
            return false;
        };
        self.begin_request(&provider, operation)
    }

    /// The provider and address the reviewer last asked to open.
    pub(crate) fn last_opened(&self) -> Option<(&str, &str)> {
        match self.last_open.as_ref()? {
            (provider, ForgeOperation::Open { url, .. }) => Some((provider, url)),
            _ => None,
        }
    }

    fn begin_request(&mut self, provider: &str, operation: ForgeOperation) -> bool {
        let Some(declared) = self.provider(provider) else {
            return false;
        };
        let plugin = declared.plugin.clone();
        let title = declared.title.clone();
        self.generation = self.generation.wrapping_add(1).max(1);
        self.selected = Some(provider.to_owned());
        self.request = Some(ForgeRequest {
            generation: self.generation,
            plugin,
            provider: provider.to_owned(),
            title,
            operation,
        });
        self.reviews = None;
        self.failure = None;
        self.responses.clear();
        self.round = 0;
        self.fetching = false;
        // What was said on the previous review is not said on this one, and a
        // reply being prepared for it belongs to nothing now.
        self.forget_discussion();
        true
    }

    /// The request the given provider's component must answer, if any.
    pub(crate) fn request_for(&self, provider: &str) -> Option<&ForgeRequest> {
        self.request
            .as_ref()
            .filter(|request| request.provider == provider)
    }

    /// What the forge component should do for one materialization.
    pub(crate) fn surface_step(&self, provider: &str, token: u64) -> ForgeStep {
        if self
            .provider(provider)
            .is_none_or(|entry| entry.session != token)
        {
            return ForgeStep::Stale;
        }
        if let Some(failure) = &self.failure {
            return ForgeStep::Error(failure.message.clone());
        }
        if self.selected.as_deref() != Some(provider) {
            return ForgeStep::Idle;
        }
        if self.reviews.is_some() {
            return ForgeStep::Ready;
        }
        if self.fetching {
            return ForgeStep::Pending;
        }
        match self.request_for(provider) {
            Some(request) => ForgeStep::Compute(request.clone()),
            None => ForgeStep::Pending,
        }
    }

    /// The operation and the responses so far, as the JSON text the provider's
    /// review function receives.
    ///
    /// Only response bodies a provider parses cross as text; file content is
    /// referred to by id and read by the host. Neither contains a credential.
    pub(crate) fn request_payload(&self, request: &ForgeRequest) -> (String, String) {
        use serde_json::json;
        let operation = match &request.operation {
            ForgeOperation::Threads { url, .. } => json!({"kind": "threads", "url": url}),
            ForgeOperation::Reply { url, root, text } => {
                json!({"kind": "reply", "url": url, "thread": root, "text": text})
            }
            ForgeOperation::Written { url, root } => {
                json!({"kind": "written", "url": url, "thread": root})
            }
            ForgeOperation::Revisions { url } => json!({"kind": "revisions", "url": url}),
            ForgeOperation::Commits { url, pinned: None } => json!({"kind": "commits", "url": url}),
            ForgeOperation::Commits {
                url,
                pinned: Some(pinned),
            } => json!({
                "kind": "commits",
                "url": url,
                "pinned": {"base": pinned.base, "head": pinned.head},
            }),
            ForgeOperation::Submit { url, submission } => {
                submission::operation_json(url, submission)
            }
            ForgeOperation::Submitted { url } => json!({"kind": "submitted", "url": url}),
            ForgeOperation::List => json!({"kind": "list"}),
            ForgeOperation::Waiting { repository } => {
                json!({"kind": "list", "repository": repository})
            }
            ForgeOperation::Open { url, pinned: None } => json!({"kind": "open", "url": url}),
            ForgeOperation::Open {
                url,
                pinned: Some(pinned),
            } => json!({
                "kind": "open",
                "url": url,
                "pinned": {"base": pinned.base, "head": pinned.head},
            }),
        };
        let mut text_budget = exchange::MAX_TEXT_BYTES;
        let responses: Vec<serde_json::Value> = self
            .responses_of(request.generation)
            .iter()
            .map(|response| {
                let utf8 = response
                    .body
                    .as_deref()
                    .is_some_and(|body| std::str::from_utf8(body).is_ok());
                let text = match (&response.body, response.body_use) {
                    (Some(body), BodyUse::Text) if utf8 && body.len() <= text_budget => {
                        text_budget -= body.len();
                        Some(String::from_utf8_lossy(body).into_owned())
                    }
                    _ => None,
                };
                json!({
                    "id": response.id,
                    "status": response.status,
                    "authenticated": response.authenticated,
                    "utf8": utf8,
                    "size": response.body.as_ref().map(Vec::len),
                    "link": response.link,
                    "text": text,
                })
            })
            .collect();
        (
            operation.to_string(),
            serde_json::Value::Array(responses).to_string(),
        )
    }

    /// What the host fetched for the current request so far.
    pub(crate) fn responses(&self) -> &[ProviderResponse] {
        &self.responses
    }

    /// The reviews the selected source supplied, when a result is current.
    pub(crate) fn reviews(&self) -> Option<&ReviewSet> {
        self.reviews.as_ref()
    }

    /// The provider whose reviews are being requested, while nothing has
    /// answered yet.
    #[cfg(test)]
    pub(crate) fn loading(&self) -> Option<&str> {
        if self.reviews.is_some() || self.failure.is_some() {
            return None;
        }
        self.request
            .as_ref()
            .map(|request| request.provider.as_str())
    }

    /// The operation the current request performs, as a short phrase for the
    /// loading line.
    pub(crate) fn is_opening(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| matches!(request.operation, ForgeOperation::Open { .. }))
    }

    /// The latest request failure, if any.
    pub(crate) fn failure(&self) -> Option<&ForgeFailure> {
        self.failure.as_ref()
    }

    /// The latest request failure's message, if any.
    pub(crate) fn error(&self) -> Option<&str> {
        self.failure
            .as_ref()
            .map(|failure| failure.message.as_str())
    }

    /// Stores a validated review set if it still answers the current request.
    ///
    /// `token` is the load session of the surface that answered: a result from
    /// an unloaded or replaced load is dropped.
    pub(crate) fn store_result(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        set: ReviewSet,
    ) -> bool {
        let Some(request) = self.request.as_ref() else {
            return false;
        };
        if self
            .provider(provider)
            .is_none_or(|entry| entry.session != token)
            || request.generation != generation
            || request.provider != provider
        {
            return false;
        }
        self.reviews = Some(set);
        self.failure = None;
        self.begin_threads_after_open();
        true
    }

    /// Records a failure that is visible near the source.
    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        self.fail_with(ForgeFailureKind::Other, message);
    }

    /// Records a failure of one kind.
    pub(crate) fn fail_with(&mut self, kind: ForgeFailureKind, message: impl Into<String>) {
        self.reviews = None;
        self.fetching = false;
        self.failure = Some(ForgeFailure::new(kind, message));
    }

    /// Accepts a provider's request for host-made requests and prepares them.
    ///
    /// Returns `None` when the answer no longer belongs to the current request
    /// or the host refuses the fetch, in which case the failure is recorded.
    pub(crate) fn begin_fetch(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        requests: Vec<ProviderRequest>,
    ) -> Option<FetchJob> {
        let current = self.request.as_ref()?;
        let declared = self.provider(provider)?;
        if declared.session != token
            || current.generation != generation
            || current.provider != provider
            || self.fetching
        {
            return None;
        }
        if self.round >= exchange::MAX_ROUNDS {
            self.fail(format!(
                "{} did not finish after {} rounds of requests.",
                declared.title,
                exchange::MAX_ROUNDS
            ));
            return None;
        }
        if requests
            .iter()
            .any(|request| self.responses.iter().any(|seen| seen.id == request.id))
        {
            self.fail("The provider repeated a request id from an earlier round.");
            return None;
        }
        let base = self
            .api_overrides
            .get(provider)
            .cloned()
            .or_else(|| declared.api_base.clone());
        let Some(base) = base else {
            let title = declared.title.clone();
            self.fail(format!(
                "{title} declared no API address for the host to use."
            ));
            return None;
        };
        let token = self
            .accounts
            .as_ref()
            .and_then(|accounts| accounts.token(provider));
        self.fetching = true;
        Some(FetchJob {
            generation,
            base,
            token,
            requests,
        })
    }

    /// Takes the outcome of a fetch, if it still answers the current request.
    pub(crate) fn finish_fetch(
        &mut self,
        generation: u64,
        outcome: Result<Vec<ProviderResponse>, exchange::Unreachable>,
    ) -> bool {
        if self.is_side_generation(generation) {
            return self.finish_side_fetch(generation, outcome);
        }
        if !self.fetching
            || self
                .request
                .as_ref()
                .is_none_or(|request| request.generation != generation)
        {
            return false;
        }
        match outcome {
            Ok(responses) => {
                self.responses.extend(responses);
                self.round += 1;
                self.fetching = false;
            }
            Err(exchange::Unreachable(reason)) => {
                let title = self
                    .request
                    .as_ref()
                    .map_or_else(|| "the service".to_owned(), |request| request.title.clone());
                self.fail_with(
                    ForgeFailureKind::Unreachable,
                    format!("Couldn't reach {title}: {reason}."),
                );
            }
        }
        true
    }

    /// The API address requests to `provider` go to.
    pub(crate) fn api_base(&self, provider: &str) -> Option<String> {
        self.api_overrides.get(provider).cloned().or_else(|| {
            self.provider(provider)
                .and_then(|entry| entry.api_base.clone())
        })
    }

    /// Whether the reviewer has connected an account for `provider`.
    pub(crate) fn account_connected(&self, provider: &str) -> bool {
        self.accounts
            .as_ref()
            .is_some_and(|accounts| accounts.is_connected(provider))
    }

    /// Keeps `token` as `provider`'s account.
    pub(crate) fn connect_account(&self, provider: &str, token: &str) -> Result<(), String> {
        if self.provider(provider).is_none() {
            return Err("That provider is not loaded.".to_owned());
        }
        match &self.accounts {
            Some(accounts) => accounts.connect(provider, token),
            None => Err("Accounts are unavailable.".to_owned()),
        }
    }

    /// Forgets `provider`'s account.
    pub(crate) fn disconnect_account(&self, provider: &str) -> Result<(), String> {
        match &self.accounts {
            Some(accounts) => accounts.disconnect(provider),
            None => Ok(()),
        }
    }
}

/// Validates one supplied review set against the request it answers and
/// translates it into the review model.
///
/// Every identity is validated, every string and collection is bounded, text
/// content becomes review text, and any other content keeps its declared media
/// type, schema, and bytes. A value that does not match the contract is refused
/// with a message naming where it was wrong; nothing is truncated or guessed.
#[cfg(test)]
pub(crate) fn translate_result(
    value: &ComponentDataValue,
    request: &ForgeRequest,
) -> Result<ReviewSet, String> {
    read_reviews(&plain::plain(value)?, request, &[])
}

/// [`read_reviews`] of the runtime's `value`, converted as
/// [`translate_answer`] converts it.
#[cfg(test)]
fn translate_reviews(
    value: &ComponentDataValue,
    request: &ForgeRequest,
    responses: &[ProviderResponse],
) -> Result<ReviewSet, String> {
    read_reviews(&plain::plain(value)?, request, responses)
}

#[cfg(test)]
pub(crate) use plain::plain;

/// Reads what a provider answered: reviews, a request for the host to make
/// some requests, or the reason it cannot supply a review.
///
/// This is the host's edge: the runtime's answer is converted to plain data
/// once, within the runtime's own bounds on one answer, and every family reads
/// only that.
pub(crate) fn translate_answer(
    value: &ComponentDataValue,
    request: &ForgeRequest,
    responses: &[ProviderResponse],
) -> Result<Answer, String> {
    let value = &plain::plain(value)?;
    let fields = as_object(value, "the answer")?;
    let schema = as_string(field(fields, "schema", "the answer")?, "schema")?;
    match schema {
        RESULT_SCHEMA => read_reviews(value, request, responses).map(Answer::Reviews),
        FETCH_SCHEMA => {
            only(
                fields,
                &["schema", "request", "provider", "requests"],
                "the fetch",
            )?;
            echo(fields, request, "the fetch")?;
            let requests = exchange::read_requests(field(fields, "requests", "the fetch")?)?;
            Ok(Answer::Fetch(requests))
        }
        proofread_forge_protocol::THREADS_SCHEMA => discussion::read_threads(value, request),
        proofread_forge_protocol::WRITE_SCHEMA => discussion::read_prepared(value, request),
        proofread_forge_protocol::COMMENT_SCHEMA => discussion::read_comment(value, request),
        proofread_forge_protocol::REVISIONS_SCHEMA => revisions::read_revisions(value, request),
        proofread_forge_protocol::COMMITS_SCHEMA => commits::read_commits(value, request),
        proofread_forge_protocol::WAITING_SCHEMA => waiting::read_waiting(value, request),
        submission::SUBMITTED_SCHEMA => submission::read_submitted(value, request),
        FAILURE_SCHEMA => {
            only(
                fields,
                &["schema", "request", "provider", "kind", "message"],
                "the failure",
            )?;
            echo(fields, request, "the failure")?;
            let kind = as_string(field(fields, "kind", "the failure")?, "kind")?;
            let kind = ForgeFailureKind::parse(kind).ok_or_else(|| {
                format!("the failure kind `{kind}` is not one this contract names")
            })?;
            let message = text(
                field(fields, "message", "the failure")?,
                "message",
                "the failure",
                MAX_FAILURE_MESSAGE,
            )?;
            Ok(Answer::Failure(ForgeFailure::new(kind, message)))
        }
        other => Err(format!(
            "the answer schema is `{other}`, expected `{RESULT_SCHEMA}`, `{FETCH_SCHEMA}`, \
             `{FAILURE_SCHEMA}`, `{}`, `{}`, `{}`, `{}`, `{}`, `{}` or `{}`",
            proofread_forge_protocol::THREADS_SCHEMA,
            proofread_forge_protocol::WRITE_SCHEMA,
            proofread_forge_protocol::COMMENT_SCHEMA,
            proofread_forge_protocol::REVISIONS_SCHEMA,
            proofread_forge_protocol::COMMITS_SCHEMA,
            proofread_forge_protocol::WAITING_SCHEMA,
            submission::SUBMITTED_SCHEMA
        )),
    }
}

/// The request an answer must answer, as the protocol crate reads it.
///
/// Every operation is named, so a new one cannot be read as another by
/// default.
fn expected(request: &ForgeRequest) -> proofread_forge_protocol::Request<'_> {
    use proofread_forge_protocol::Operation;
    proofread_forge_protocol::Request {
        generation: request.generation,
        provider: &request.provider,
        operation: match &request.operation {
            ForgeOperation::Waiting { .. } => Operation::Waiting,
            ForgeOperation::Commits { .. } => Operation::Commits,
            ForgeOperation::Threads { review, .. } => Operation::Threads { review },
            ForgeOperation::Reply { text, .. } => Operation::Reply { text },
            ForgeOperation::Submit { submission, .. } => Operation::Submit { submission },
            ForgeOperation::List
            | ForgeOperation::Open { .. }
            | ForgeOperation::Written { .. }
            | ForgeOperation::Revisions { .. }
            | ForgeOperation::Submitted { .. } => Operation::Other,
        },
    }
}

/// Checks that an answer names the current generation and provider.
fn echo(fields: &[(String, Value)], request: &ForgeRequest, at: &str) -> Result<(), String> {
    proofread_forge_protocol::echo(fields, &expected(request), at)
}

fn read_reviews(
    value: &Value,
    request: &ForgeRequest,
    responses: &[ProviderResponse],
) -> Result<ReviewSet, String> {
    let fields = as_object(value, "the review set")?;
    only(
        fields,
        &["schema", "request", "provider", "reviews"],
        "the review set",
    )?;

    let schema = as_string(field(fields, "schema", "the review set")?, "schema")?;
    if schema != RESULT_SCHEMA {
        return Err(format!(
            "the review set schema is `{schema}`, expected `{RESULT_SCHEMA}`"
        ));
    }

    let generation = match field(fields, "request", "the review set")? {
        Value::Number(value) if value.is_finite() && value.fract() == 0. && *value >= 1. => {
            *value as u64
        }
        other => {
            return Err(format!(
                "`request` must be a whole review generation, got {}",
                describe(other)
            ));
        }
    };
    if generation != request.generation {
        return Err(format!(
            "the review set answers generation {generation}, but generation {} is current",
            request.generation
        ));
    }

    let provider = as_string(field(fields, "provider", "the review set")?, "provider")?;
    if provider != request.provider {
        return Err(format!(
            "the review set belongs to another provider (`{provider}`, not `{}`)",
            request.provider
        ));
    }

    let reviews = as_array(field(fields, "reviews", "the review set")?, "reviews")?;
    if reviews.len() > MAX_REVIEWS {
        return Err(format!(
            "the review set carries {} reviews; at most {MAX_REVIEWS} are accepted",
            reviews.len()
        ));
    }

    let mut budget = MAX_RESULT_BYTES;
    let mut review_ids = std::collections::BTreeSet::new();
    let mut comparison_ids = std::collections::BTreeSet::new();
    let mut translated = Vec::with_capacity(reviews.len());
    for (index, review) in reviews.iter().enumerate() {
        let at = format!("review {index}");
        let fields = as_object(review, &at)?;
        only(
            fields,
            &[
                "id",
                "title",
                "context",
                "description",
                "revisions",
                "comparisons",
            ],
            &at,
        )?;

        let id = identity(field(fields, "id", &at)?, "id", &at, MAX_REVIEW_ID)?;
        let title = text(field(fields, "title", &at)?, "title", &at, MAX_REVIEW_TITLE)?;
        let context = text(
            field(fields, "context", &at)?,
            "context",
            &at,
            MAX_REVIEW_CONTEXT,
        )?;
        let description = match optional(fields, "description") {
            Some(value) => description_text(value, &at)?,
            None => String::new(),
        };
        let revisions = match optional(fields, "revisions") {
            Some(value) => translate_revisions(value, &at)?,
            None => Vec::new(),
        };
        let review_id = format!("forge/{}/review/{id}", request.provider);
        if review_id.chars().count() > MAX_REVIEW_ID {
            return Err(format!("{at} id is too long once translated"));
        }
        if !review_ids.insert(review_id.clone()) {
            return Err(format!("{at} id `{id}` was already supplied"));
        }

        let comparisons = as_array(
            field(fields, "comparisons", &at)?,
            &format!("{at} comparisons"),
        )?;
        if comparisons.len() > MAX_COMPARISONS {
            return Err(format!(
                "{at} carries {} comparisons; at most {MAX_COMPARISONS} are accepted",
                comparisons.len()
            ));
        }
        let mut list = Vec::with_capacity(comparisons.len());
        for (position, comparison) in comparisons.iter().enumerate() {
            let at = format!("{at} comparison {position}");
            list.push(translate_comparison(
                comparison,
                &at,
                request,
                responses,
                &mut budget,
                &mut comparison_ids,
            )?);
        }
        translated.push(Review::new(
            ReviewMetadata::new(ReviewId::new(review_id), title, context)
                .with_description(description)
                .with_revisions(revisions),
            list,
        ));
    }

    Ok(ReviewSet::new(
        ReviewSource::new(
            ReviewSourceId::new(format!("forge/{}", request.provider)),
            request.title.clone(),
            SourceProvenance::Extension,
        ),
        translated,
    ))
}

/// Translates one review's comparison, naming its place in any refusal.
fn translate_comparison(
    value: &Value,
    at: &str,
    request: &ForgeRequest,
    responses: &[ProviderResponse],
    budget: &mut usize,
    seen: &mut std::collections::BTreeSet<String>,
) -> Result<Comparison, String> {
    let fields = as_object(value, at)?;
    only(
        fields,
        &["id", "original", "modified", "files", "later", "files_note"],
        at,
    )?;

    let id = identity(field(fields, "id", at)?, "id", at, MAX_COMPARISON_ID)?;
    let comparison_id = format!("forge/{}/comparison/{id}", request.provider);
    if comparison_id.chars().count() > MAX_COMPARISON_ID {
        return Err(format!("{at} id is too long once translated"));
    }
    if !seen.insert(comparison_id.clone()) {
        return Err(format!("{at} id `{id}` was already supplied"));
    }

    let original = translate_snapshot(
        field(fields, "original", at)?,
        &format!("{at} original snapshot"),
        "original",
        &comparison_id,
    )?;
    let modified = translate_snapshot(
        field(fields, "modified", at)?,
        &format!("{at} modified snapshot"),
        "modified",
        &comparison_id,
    )?;

    let files = as_array(field(fields, "files", at)?, &format!("{at} files"))?;
    if files.len() > MAX_FILES {
        return Err(format!(
            "{at} carries {} files; at most {MAX_FILES} are accepted",
            files.len()
        ));
    }
    let later = optional(fields, "later")
        .map(|value| translate_later(value, &format!("{at} later")))
        .transpose()?;
    let mut changed = Vec::with_capacity(files.len());
    for (position, file) in files.iter().enumerate() {
        let at = format!("{at} file {position}");
        changed.push(translate_file(
            file,
            &at,
            responses,
            budget,
            later.as_ref(),
        )?);
    }

    let comparison = Comparison::new(
        ComparisonId::new(comparison_id),
        original,
        modified,
        changed,
    );
    Ok(match optional(fields, "files_note") {
        None => comparison,
        Some(value) => comparison.with_files_note(text(value, "files_note", at, MAX_FILES_NOTE)?),
    })
}

fn translate_snapshot(
    value: &Value,
    at: &str,
    side: &str,
    comparison: &str,
) -> Result<Snapshot, String> {
    let fields = as_object(value, at)?;
    only(fields, &["id", "label"], at)?;
    let id = identity(field(fields, "id", at)?, "id", at, MAX_SNAPSHOT_ID)?;
    let label = text(field(fields, "label", at)?, "label", at, MAX_SNAPSHOT_LABEL)?;
    let id = format!("{comparison}/{side}/{id}");
    if id.chars().count() > MAX_SNAPSHOT_ID {
        return Err(format!("{at} id is too long once translated"));
    }
    Ok(Snapshot::new(SnapshotId::new(id), label))
}

fn translate_file(
    value: &Value,
    at: &str,
    responses: &[ProviderResponse],
    budget: &mut usize,
    later: Option<&Later>,
) -> Result<ChangedFile, String> {
    if let Value::Array(cells) = value {
        return translate_row(cells, at, later);
    }
    let fields = as_object(value, at)?;
    only(
        fields,
        &[
            "path",
            "original_path",
            "original_mode",
            "modified_mode",
            "original",
            "modified",
        ],
        at,
    )?;
    let path = text(field(fields, "path", at)?, "path", at, MAX_PATH)?;
    // A renamed file names the path it had, so its original side is not
    // mistaken for the same file at the same path.
    let previous = fields
        .iter()
        .find(|(name, _)| name == "original_path")
        .map(|(_, value)| text(value, "original_path", at, MAX_PATH))
        .transpose()?;
    let original = translate_side(
        field(fields, "original", at)?,
        &format!("{at} original"),
        responses,
        budget,
    )?;
    let modified = translate_side(
        field(fields, "modified", at)?,
        &format!("{at} modified"),
        responses,
        budget,
    )?;
    if original.is_none() && modified.is_none() {
        return Err(format!(
            "{at} path `{path}`: a changed file needs at least one side"
        ));
    }
    let original_mode = mode(fields, "original_mode", at, original.is_some())?;
    let modified_mode = mode(fields, "modified_mode", at, modified.is_some())?;
    let original = side_of(
        previous.as_deref().unwrap_or(&path),
        original,
        original_mode,
        None,
    );
    let modified = side_of(&path, modified, modified_mode, None);
    Ok(ChangedFile::new(FileId::new(path), original, modified))
}

/// Where a comparison's read-later sides are read from: one template for each
/// side, in which `{path}` stands for the side's path, and the media type to ask
/// for.
struct Later {
    original: String,
    modified: String,
    accept: Option<String>,
}

const PATH_MARK: &str = "{path}";

fn translate_later(value: &Value, at: &str) -> Result<Later, String> {
    let fields = as_object(value, at)?;
    only(fields, &["original", "modified", "accept"], at)?;
    let template = |name: &str| -> Result<String, String> {
        let template = as_string(field(fields, name, at)?, &format!("{at} {name}"))?;
        if template.matches(PATH_MARK).count() != 1 {
            return Err(format!(
                "{at} {name} must be a path with `{PATH_MARK}` in it exactly once"
            ));
        }
        proofread_forge_protocol::validate_path(&template.replace(PATH_MARK, "x"))
            .map_err(|problem| format!("{at} {name}: {problem}"))?;
        Ok(template.to_owned())
    };
    let accept = optional(fields, "accept")
        .map(|value| as_string(value, &format!("{at} accept")))
        .transpose()?;
    if let Some(accept) = accept
        && !proofread_forge_protocol::is_media_type(accept)
    {
        return Err(format!("{at} accept is not a plain media type"));
    }
    Ok(Later {
        original: template("original")?,
        modified: template("modified")?,
        accept: accept.map(str::to_owned),
    })
}

/// `path` with each segment percent-encoded, as a URL path carries it.
fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|segment| {
            let mut encoded = String::new();
            for byte in segment.bytes() {
                if byte.is_ascii_alphanumeric()
                    || matches!(
                        byte,
                        b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
                    )
                {
                    encoded.push(char::from(byte));
                } else {
                    encoded.push_str(&format!("%{byte:02X}"));
                }
            }
            encoded
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// One changed file as a compact row: `[path, original_path, original, modified]`.
///
/// A row exists so a review of hundreds of files fits the script runtime's
/// allowance for one answer (4096 values and 1024 object keys, which an object
/// per file would spend on its keys alone). Each side is `null` (the file has no
/// such side) or `[mode, identity]`: the side's mode (or `null` when unknown)
/// and the forge's own identity for its content, which the review needs because
/// nothing of the content is loaded. The side is read when the file is opened,
/// from the comparison's `later` template for that side.
fn translate_row(cells: &[Value], at: &str, later: Option<&Later>) -> Result<ChangedFile, String> {
    let [path, previous, original, modified] = cells else {
        return Err(format!(
            "{at} is a row of four values (path, original path, original side, modified \
             side); got {}",
            cells.len()
        ));
    };
    let path = text(path, "path", at, MAX_PATH)?;
    let previous = match previous {
        Value::Null => None,
        other => Some(text(other, "original_path", at, MAX_PATH)?),
    };
    let original_path = previous.clone().unwrap_or_else(|| path.clone());
    let side = |cell: &Value,
                name: &str,
                side_path: &str,
                template: fn(&Later) -> &str|
     -> Result<FileSide, String> {
        let Value::Array(parts) = cell else {
            return if matches!(cell, Value::Null) {
                Ok(FileSide::Missing)
            } else {
                Err(format!("{at} {name} must be null or [mode, identity]"))
            };
        };
        let [mode_cell, identity_cell] = parts.as_slice() else {
            return Err(format!("{at} {name} must be null or [mode, identity]"));
        };
        let later = later.ok_or_else(|| {
            format!("{at} reads {name} later, but its comparison names no `later` templates")
        })?;
        let mode = match mode_cell {
            Value::Null => None,
            other => Some(mode_text(other, &format!("{name} mode"), at)?),
        };
        let identity = match identity_cell {
            Value::Null => None,
            other => Some(identity(
                other,
                &format!("{name} identity"),
                at,
                MAX_CONTENT_ID,
            )?),
        };
        let Some(identity) = identity else {
            return Err(format!(
                "{at} {name} needs an identity: nothing of its content is loaded, so without \
                 one it could not tell one change from another"
            ));
        };
        let expanded = template(later).replacen(PATH_MARK, &encode_path(side_path), 1);
        proofread_forge_protocol::validate_path(&expanded)
            .map_err(|problem| format!("{at} {name} read path: {problem}"))?;
        let content = Content::unloaded_to_read_later(proofread_review::ReadLater::new(
            expanded,
            later.accept.as_deref().map(Into::into),
        ));
        let mut facts = SideFacts::new().with_identity(identity);
        if let Some(mode) = mode {
            facts = facts.with_mode(mode);
        }
        Ok(FileSide::present_with(side_path, content, facts))
    };
    let original = side(original, "original", &original_path, |later| {
        &later.original
    })?;
    let modified = side(modified, "modified", &path, |later| &later.modified)?;
    if original.is_missing() && modified.is_missing() {
        return Err(format!(
            "{at} path `{path}`: a changed file needs at least one side"
        ));
    }
    Ok(ChangedFile::new(FileId::new(path), original, modified))
}

/// The most characters a content identity carries.
const MAX_CONTENT_ID: usize = 128;

/// The most characters a file mode carries (Git writes six octal digits).
const MAX_MODE: usize = 8;

/// One side's declared mode, which only a side that exists can have.
fn mode(
    fields: &[(String, Value)],
    name: &str,
    at: &str,
    present: bool,
) -> Result<Option<String>, String> {
    let Some(value) = optional(fields, name) else {
        return Ok(None);
    };
    if !present {
        return Err(format!(
            "{at} declares `{name}` for a side the file does not have"
        ));
    }
    mode_text(value, name, at).map(Some)
}

/// A file mode: one to eight octal digits, such as `100644`.
fn mode_text(value: &Value, name: &str, at: &str) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    if value.is_empty() || value.len() > MAX_MODE || !value.chars().all(|ch| ch.is_digit(8)) {
        return Err(format!(
            "{at} {name} must be one to {MAX_MODE} octal digits, such as `100644`; got {value:?}"
        ));
    }
    Ok(value.to_owned())
}

/// One explicit file side: present content, or an explicit missing side.
fn side_of(
    path: &str,
    content: Option<Content>,
    mode: Option<String>,
    identity: Option<String>,
) -> FileSide {
    let Some(content) = content else {
        return FileSide::Missing;
    };
    if mode.is_none() && identity.is_none() {
        return FileSide::present(path, content);
    }
    let mut facts = SideFacts::new();
    if let Some(mode) = mode {
        facts = facts.with_mode(mode);
    }
    if let Some(identity) = identity {
        facts = facts.with_identity(identity);
    }
    FileSide::present_with(path, content, facts)
}

/// One side's content, or `None` when the provider declared it absent.
fn translate_side(
    value: &Value,
    at: &str,
    responses: &[ProviderResponse],
    budget: &mut usize,
) -> Result<Option<Content>, String> {
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    let fields = as_object(value, at)?;
    if fields.iter().any(|(name, _)| name == "response") {
        return translate_response_side(fields, at, responses, budget).map(Some);
    }
    only(fields, &["media", "schema", "encoding", "bytes"], at)?;
    let media = as_string(field(fields, "media", at)?, &format!("{at} media"))?;
    let schema = as_string(field(fields, "schema", at)?, &format!("{at} schema"))?;
    let encoding = as_string(field(fields, "encoding", at)?, &format!("{at} encoding"))?;
    if encoding != crate::wire::CONTENT_ENCODING_BASE64 {
        return Err(format!(
            "{at} declares content encoding {encoding:?}; this contract carries `{}`",
            crate::wire::CONTENT_ENCODING_BASE64
        ));
    }
    for (name, value) in [("media", media), ("schema", schema)] {
        if value.is_empty()
            || value.len() > MAX_CONTENT_IDENTITY
            || !value.chars().all(|ch| {
                ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '+' | '/' | '_' | ';' | '=')
            })
        {
            return Err(format!(
                "{at} {name} must be at most {MAX_CONTENT_IDENTITY} token characters"
            ));
        }
    }
    let encoded = as_string(field(fields, "bytes", at)?, &format!("{at} bytes"))?;
    let bytes = crate::wire::decode(encoded, &format!("{at} content"), budget)?;
    if media == Content::TEXT_MEDIA_TYPE && schema == Content::TEXT_SCHEMA {
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("{at} content is declared text but is not valid UTF-8"))?;
        return Ok(Some(Content::text(text)));
    }
    Ok(Some(Content::artifact(media, schema, bytes)))
}

/// A side whose content is a response the host fetched, named by id.
///
/// The provider never handles the bytes: it says which response holds this
/// side, and the host reads them. Text becomes review text; any other bytes
/// keep an opaque media type. A side larger than the retained limit, or past the
/// shared budget, is described as not loaded with its real size.
fn translate_response_side(
    fields: &[(String, Value)],
    at: &str,
    responses: &[ProviderResponse],
    budget: &mut usize,
) -> Result<Content, String> {
    only(fields, &["response"], at)?;
    let id = as_string(field(fields, "response", at)?, &format!("{at} response"))?;
    let response = responses
        .iter()
        .find(|response| response.id == id)
        .ok_or_else(|| format!("{at} refers to response `{id}`, which the host never made"))?;
    if response.body_use != BodyUse::Content {
        return Err(format!(
            "{at} refers to response `{id}`, which was requested as text, not content"
        ));
    }
    if response.status != 200 {
        return Err(format!(
            "{at} refers to response `{id}`, which the service answered with status {}",
            response.status
        ));
    }
    let Some(body) = response.body.as_deref() else {
        return Ok(Content::unloaded_unknown_size(
            Content::TEXT_MEDIA_TYPE,
            Content::TEXT_SCHEMA,
        ));
    };
    let text = std::str::from_utf8(body).ok();
    let (media, schema) = match text {
        Some(_) => (Content::TEXT_MEDIA_TYPE, Content::TEXT_SCHEMA),
        None => (BLOB_MEDIA, BLOB_SCHEMA),
    };
    if body.len() > MAX_SIDE_BYTES || body.len() > *budget {
        return Ok(Content::unloaded(media, schema, body.len() as u64));
    }
    *budget -= body.len();
    Ok(match text {
        Some(text) => Content::text(text),
        None => Content::artifact(media, schema, body.to_vec()),
    })
}

fn translate_revisions(value: &Value, at: &str) -> Result<Vec<ReviewRevision>, String> {
    let at = format!("{at} revisions");
    let items = as_array(value, &at)?;
    if items.len() > MAX_REVISIONS {
        return Err(format!(
            "{at} carries {}; at most {MAX_REVISIONS} are accepted",
            items.len()
        ));
    }
    let mut revisions = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("{at} {index}");
        let fields = as_object(item, &at)?;
        only(fields, &["role", "name", "id"], &at)?;
        let role = text(field(fields, "role", &at)?, "role", &at, MAX_REVISION_ROLE)?;
        let name = text(field(fields, "name", &at)?, "name", &at, MAX_REVISION_NAME)?;
        let id = identity(field(fields, "id", &at)?, "id", &at, MAX_REVISION_ID)?;
        revisions.push(ReviewRevision::new(role, PinnedRevision::new(name, id)));
    }
    Ok(revisions)
}

/// A review's long description: printable text with its own line breaks.
fn description_text(value: &Value, at: &str) -> Result<String, String> {
    let value = as_string(value, &format!("{at} description"))?;
    if value.chars().count() > MAX_DESCRIPTION
        || value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t' | '\r'))
    {
        return Err(format!(
            "{at} description must be printable text of at most {MAX_DESCRIPTION} characters"
        ));
    }
    Ok(value.replace("\r\n", "\n").trim_end().to_owned())
}

/// The application-global holder of the forge bridge.
pub(crate) struct ForgeBridge {
    state: Rc<RefCell<ForgeState>>,
}

impl Global for ForgeBridge {}

impl ForgeBridge {
    /// Installs the forge bridge for this application, or reuses the existing
    /// one.
    pub(crate) fn install(cx: &mut App) -> Rc<RefCell<ForgeState>> {
        if let Some(bridge) = cx.try_global::<Self>() {
            return bridge.state.clone();
        }
        let state = Rc::new(RefCell::new(ForgeState::default()));
        cx.set_global(Self {
            state: state.clone(),
        });
        state
    }

    /// The bridge's state, if a host installed one.
    pub(crate) fn state(cx: &App) -> Option<Rc<RefCell<ForgeState>>> {
        cx.try_global::<Self>().map(|bridge| bridge.state.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_mapped_to_the_operation_the_protocol_checks_an_answer_against() {
        use proofread_forge_protocol::Operation;
        let request = |operation| ForgeRequest {
            generation: 9,
            plugin: "plugin".to_owned(),
            provider: "github".to_owned(),
            title: "GitHub".to_owned(),
            operation,
        };
        let url = || "https://example.test/pull/1".to_owned();
        let review = ReviewId::new("github:octo/proofread#1");
        let submission = Submission::of_draft(
            &proofread_review::ReviewDraft::new(ReviewSourceId::new("github"), review.clone()),
            proofread_review::Destination::Forge,
            &proofread_review::Delivered::none(),
            Verdict::Approve,
            "aaaa",
            "bbbb",
        )
        .expect("an approval stands alone");
        let mapping = [
            (ForgeOperation::List, Operation::Other),
            (
                ForgeOperation::Waiting {
                    repository: "owner/repo".to_owned(),
                },
                Operation::Waiting,
            ),
            (
                ForgeOperation::Open {
                    url: url(),
                    pinned: None,
                },
                Operation::Other,
            ),
            (
                ForgeOperation::Threads {
                    url: url(),
                    review: review.clone(),
                },
                Operation::Threads { review: &review },
            ),
            (
                ForgeOperation::Reply {
                    url: url(),
                    root: "1001".to_owned(),
                    text: "Thanks!".to_owned(),
                },
                Operation::Reply { text: "Thanks!" },
            ),
            (
                ForgeOperation::Written {
                    url: url(),
                    root: "1001".to_owned(),
                },
                Operation::Other,
            ),
            (ForgeOperation::Revisions { url: url() }, Operation::Other),
            (
                ForgeOperation::Commits {
                    url: url(),
                    pinned: None,
                },
                Operation::Commits,
            ),
            (
                ForgeOperation::Submit {
                    url: url(),
                    submission: submission.clone(),
                },
                Operation::Submit {
                    submission: &submission,
                },
            ),
            (ForgeOperation::Submitted { url: url() }, Operation::Other),
        ];
        for (operation, wanted) in mapping {
            let request = request(operation);
            let expected = expected(&request);
            assert_eq!(expected.operation, wanted, "{:?}", request.operation);
            assert_eq!((expected.generation, expected.provider), (9, "github"));
        }
    }

    fn object(fields: Vec<(&str, ComponentDataValue)>) -> ComponentDataValue {
        ComponentDataValue::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn array(values: Vec<ComponentDataValue>) -> ComponentDataValue {
        ComponentDataValue::Array(values)
    }

    fn string(value: &str) -> ComponentDataValue {
        ComponentDataValue::String(value.to_owned())
    }

    fn number(value: f64) -> ComponentDataValue {
        ComponentDataValue::Number(value)
    }

    fn side(media: &str, schema: &str, content: &[u8]) -> ComponentDataValue {
        object(vec![
            ("media", string(media)),
            ("schema", string(schema)),
            ("encoding", string(crate::wire::CONTENT_ENCODING_BASE64)),
            ("bytes", string(&crate::wire::encode(content))),
        ])
    }

    fn absent() -> ComponentDataValue {
        ComponentDataValue::Null
    }

    fn file(
        path: &str,
        original: ComponentDataValue,
        modified: ComponentDataValue,
    ) -> ComponentDataValue {
        object(vec![
            ("path", string(path)),
            ("original", original),
            ("modified", modified),
        ])
    }

    fn comparison(id: &str, files: Vec<ComponentDataValue>) -> ComponentDataValue {
        object(vec![
            ("id", string(id)),
            (
                "original",
                object(vec![
                    ("id", string("main")),
                    ("label", string("main@1a2b3c4")),
                ]),
            ),
            (
                "modified",
                object(vec![
                    ("id", string("topic")),
                    ("label", string("topic@5d6e7f8")),
                ]),
            ),
            ("files", array(files)),
        ])
    }

    fn review(id: &str, comparisons: Vec<ComponentDataValue>) -> ComponentDataValue {
        object(vec![
            ("id", string(id)),
            ("title", string("Add the fixture forge reviews")),
            ("context", string("octo/proofread · open · main ← fixture")),
            ("comparisons", array(comparisons)),
        ])
    }

    fn result(request: &ForgeRequest, reviews: Vec<ComponentDataValue>) -> ComponentDataValue {
        object(vec![
            ("schema", string(RESULT_SCHEMA)),
            ("request", number(request.generation() as f64)),
            ("provider", string(request.provider())),
            ("reviews", array(reviews)),
        ])
    }

    fn request() -> (ForgeState, ForgeRequest) {
        let mut state = ForgeState::default();
        state.begin_load("dev.proofread.fixture.comparison");
        state
            .register_provider("fixture-forge", "Fixture forge", ProviderOptions::default())
            .expect("a bounded provider is declared");
        state.finish_load("dev.proofread.fixture.comparison");
        assert!(state.request_reviews("fixture-forge"));
        let request = state.request_for("fixture-forge").cloned().unwrap();
        (state, request)
    }

    fn text_side(text: &str) -> ComponentDataValue {
        side(
            Content::TEXT_MEDIA_TYPE,
            Content::TEXT_SCHEMA,
            text.as_bytes(),
        )
    }

    fn artifact_side(content: &[u8]) -> ComponentDataValue {
        side(
            "application/vnd.proofread.review-record",
            "proofread.review-record/1",
            content,
        )
    }

    #[test]
    fn a_provider_can_only_be_declared_while_its_plugin_loads() {
        let mut state = ForgeState::default();
        assert!(
            state
                .register_provider("fixture-forge", "Fixture forge", ProviderOptions::default())
                .is_err(),
            "no load is in progress"
        );
        state.begin_load("dev.proofread.fixture.comparison");
        let token = state
            .register_provider("fixture-forge", "Fixture forge", ProviderOptions::default())
            .expect("declared during the load");
        assert!(token >= 1);
        assert!(
            state
                .register_provider("fixture-forge", "Again", ProviderOptions::default())
                .is_err(),
            "one provider id is declared once"
        );
        state.finish_load("dev.proofread.fixture.comparison");
        assert_eq!(state.providers().len(), 1);
        assert_eq!(state.providers()[0].title(), "Fixture forge");
        assert!(
            state
                .register_provider("late", "Late", ProviderOptions::default())
                .is_err(),
            "the load token is bound to the load that issued it"
        );
    }

    #[test]
    fn providers_of_several_plugins_coexist_and_unload_one_plugin_at_a_time() {
        let mut state = ForgeState::default();
        state.begin_load("first");
        let first = state
            .register_provider("alpha", "Alpha", ProviderOptions::default())
            .expect("declared");
        state.finish_load("first");
        state.begin_load("second");
        let second = state
            .register_provider("beta", "Beta", ProviderOptions::default())
            .expect("a second plugin may declare its own provider");
        let clash = state
            .register_provider("alpha", "Alpha again", ProviderOptions::default())
            .expect_err("a provider id belongs to one plugin");
        assert!(clash.contains("`first`"), "the owner is named: {clash}");
        state.finish_load("second");
        assert_ne!(first, second, "each load keeps its own session token");
        let ids: Vec<&str> = state.providers().iter().map(|p| p.id()).collect();
        assert_eq!(ids, ["alpha", "beta"]);

        assert!(state.request_reviews("beta"));
        state.unload("first");
        let ids: Vec<&str> = state.providers().iter().map(|p| p.id()).collect();
        assert_eq!(ids, ["beta"], "only the unloaded plugin's provider goes");
        assert_eq!(state.selected(), Some("beta"), "the other selection stays");
        assert!(matches!(
            state.surface_step("beta", second),
            ForgeStep::Compute(_)
        ));
        assert!(matches!(
            state.surface_step("alpha", first),
            ForgeStep::Stale
        ));
    }

    #[test]
    fn a_supplied_result_is_translated_into_common_reviews_and_comparisons() {
        let (_state, request) = request();
        let value = result(
            &request,
            vec![review(
                "octo/proofread#12",
                vec![comparison(
                    "review-12/v1",
                    vec![
                        file("docs/forge.md", text_side("base\n"), text_side("head\n")),
                        file(
                            "fixtures/forge.record",
                            artifact_side(b"PRR1\x01\x00\x00"),
                            artifact_side(b"PRR1\x01\x00\x01"),
                        ),
                        file("docs/removed.md", text_side("gone\n"), absent()),
                    ],
                )],
            )],
        );
        let set = translate_result(&value, &request).expect("the contract is honoured");

        assert_eq!(set.source().title(), "Fixture forge");
        assert_eq!(set.source().provenance(), SourceProvenance::Extension);
        assert_eq!(set.reviews().len(), 1);
        let review = &set.reviews()[0];
        assert_eq!(
            review.metadata().id().as_str(),
            "forge/fixture-forge/review/octo/proofread#12"
        );
        assert_eq!(review.metadata().title(), "Add the fixture forge reviews");
        assert_eq!(
            review.metadata().context(),
            "octo/proofread · open · main ← fixture"
        );

        let comparison = &review.comparisons()[0];
        assert_eq!(
            comparison.id().as_str(),
            "forge/fixture-forge/comparison/review-12/v1"
        );
        assert_eq!(comparison.original().label(), "main@1a2b3c4");
        assert_eq!(comparison.modified().label(), "topic@5d6e7f8");
        assert_eq!(
            comparison.original().id().as_str(),
            "forge/fixture-forge/comparison/review-12/v1/original/main"
        );
        let files = comparison.files();
        assert_eq!(files.len(), 3);
        assert_eq!(
            files[0].original().version().unwrap().content().as_text(),
            Some("base\n"),
            "declared text is review text, not an opaque artifact"
        );
        assert_eq!(files[0].status(), proofread_review::FileStatus::Modified);
        assert_eq!(
            files[1]
                .modified()
                .version()
                .unwrap()
                .content()
                .media_type(),
            "application/vnd.proofread.review-record"
        );
        assert_eq!(
            files[1].modified().version().unwrap().content().bytes(),
            b"PRR1\x01\x00\x01"
        );
        assert_eq!(files[2].status(), proofread_review::FileStatus::Deleted);
        assert_eq!(files[2].path(), "docs/removed.md");
    }

    #[test]
    fn an_empty_review_list_is_a_valid_empty_source() {
        let (_state, request) = request();
        let value = result(&request, vec![]);
        let set = translate_result(&value, &request).expect("no reviews is a real answer");
        assert!(set.is_empty());
        assert_eq!(set.source().title(), "Fixture forge");
    }

    #[test]
    fn a_result_answering_another_generation_or_provider_is_refused() {
        let (_state, request) = request();
        let mut stale = result(&request, vec![]);
        if let ComponentDataValue::Object(fields) = &mut stale {
            fields[1].1 = number(request.generation() as f64 + 1.);
        }
        let error = translate_result(&stale, &request).expect_err("a late answer is refused");
        assert!(error.contains("generation"), "{error}");

        let mut other = result(&request, vec![]);
        if let ComponentDataValue::Object(fields) = &mut other {
            fields[2].1 = string("another-forge");
        }
        let error = translate_result(&other, &request).expect_err("another provider is refused");
        assert!(error.contains("another provider"), "{error}");

        let mut wrong_schema = result(&request, vec![]);
        if let ComponentDataValue::Object(fields) = &mut wrong_schema {
            fields[0].1 = string("proofread.forge-reviews/1");
        }
        let error = translate_result(&wrong_schema, &request).expect_err("version is enforced");
        assert!(error.contains(RESULT_SCHEMA), "{error}");
    }

    #[test]
    fn malformed_or_unknown_fields_are_refused_with_their_place_named() {
        let (_state, request) = request();

        let mut unknown = result(&request, vec![]);
        if let ComponentDataValue::Object(fields) = &mut unknown {
            fields.push(("extra".to_owned(), ComponentDataValue::Null));
        }
        let error = translate_result(&unknown, &request).expect_err("unknown fields are refused");
        assert!(error.contains("unknown field `extra`"), "{error}");

        let bad_review = result(
            &request,
            vec![object(vec![
                ("id", string("r1")),
                ("title", string("Title")),
                ("context", string("context")),
                ("comparisons", number(1.)),
            ])],
        );
        let error =
            translate_result(&bad_review, &request).expect_err("a type mismatch is refused");
        assert!(error.contains("comparisons"), "{error}");

        let bad_byte = result(
            &request,
            vec![review(
                "r1",
                vec![comparison("c1", vec![file("a.txt", absent(), absent())])],
            )],
        );
        // A file with no present side is not a change.
        let error =
            translate_result(&bad_byte, &request).expect_err("both sides absent is refused");
        assert!(
            error.contains("at least one side") || error.contains("changed"),
            "{error}"
        );

        let control = result(
            &request,
            vec![object(vec![
                ("id", string("r1")),
                ("title", string("bad\u{7}title")),
                ("context", string("context")),
                ("comparisons", array(vec![])),
            ])],
        );
        let error =
            translate_result(&control, &request).expect_err("control characters are refused");
        assert!(error.contains("title"), "{error}");
    }

    #[test]
    fn oversized_content_is_refused_rather_than_truncated() {
        let (_state, request) = request();
        let oversized = vec![b'x'; proofread_review::MAX_ARTIFACT_SIDE_BYTES + 1];
        let value = result(
            &request,
            vec![review(
                "r1",
                vec![comparison(
                    "c1",
                    vec![file(
                        "big.txt",
                        side("application/x-big", "x/1", &oversized),
                        side("application/x-big", "x/1", &oversized),
                    )],
                )],
            )],
        );
        let error = translate_result(&value, &request).expect_err("one side is bounded");
        assert!(error.contains("at most"), "{error}");
        assert!(
            error.contains(&proofread_review::MAX_ARTIFACT_SIDE_BYTES.to_string()),
            "{error}"
        );
    }

    #[test]
    fn provider_identities_are_namespaced_bounded_and_never_duplicated() {
        let (_state, request) = request();
        let duplicated = result(
            &request,
            vec![
                review(
                    "r1",
                    vec![comparison(
                        "same",
                        vec![file("a.txt", text_side("old"), text_side("new"))],
                    )],
                ),
                review(
                    "r2",
                    vec![comparison(
                        "same",
                        vec![file("b.txt", text_side("old"), text_side("new"))],
                    )],
                ),
            ],
        );
        let error = translate_result(&duplicated, &request).expect_err("comparison ids are unique");
        assert!(error.contains("already supplied"), "{error}");

        let bad_id = result(&request, vec![review("has space", vec![])]);
        let error = translate_result(&bad_id, &request).expect_err("identities are validated");
        assert!(error.contains("review 0 id"), "{error}");
    }

    #[test]
    fn a_request_for_an_undeclared_provider_is_refused_and_unload_clears_everything() {
        let (mut state, request) = request();
        assert!(!state.request_reviews("not-declared"));
        assert_eq!(state.selected(), Some("fixture-forge"));
        let value = result(&request, vec![]);
        let set = translate_result(&value, &request).expect("valid");
        assert!(state.store_result(
            state.session_of("fixture-forge"),
            request.generation(),
            "fixture-forge",
            set
        ));
        assert!(state.reviews().is_some());
        assert!(state.loading().is_none());

        state.unload("dev.proofread.fixture.comparison");
        assert!(state.providers().is_empty());
        assert!(state.selected().is_none());
        assert!(state.reviews().is_none());
        assert_eq!(state.session_of("fixture-forge"), 0);
        assert!(!state.request_reviews("fixture-forge"));
    }

    #[test]
    fn a_result_that_arrives_after_a_newer_request_is_not_stored() {
        let (mut state, request) = request();
        let old_generation = request.generation();
        let value = result(&request, vec![]);
        let set = translate_result(&value, &request).expect("valid for its own request");
        assert!(
            state.request_reviews("fixture-forge"),
            "a second request begins"
        );
        assert!(
            !state.store_result(
                state.session_of("fixture-forge"),
                old_generation,
                "fixture-forge",
                set
            ),
            "the older generation's result does not answer the current request"
        );
        assert!(state.reviews().is_none());
    }

    fn opening_state() -> (ForgeState, ForgeRequest, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-forge-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        state.configure(AccountStore::at(&directory), BTreeMap::new());
        state.begin_load("dev.proofread.github");
        let token = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(vec![ForgeCapability::Open]),
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.github.com".to_owned()),
                    ..ProviderOptions::default()
                },
            )
            .expect("declared");
        state.finish_load("dev.proofread.github");
        state
            .request_open("https://github.com/octo/proofread/pull/12")
            .expect("a provider opens github.com links");
        let request = state.request_for("github").cloned().unwrap();
        (state, request, token)
    }

    #[test]
    fn an_address_goes_to_the_provider_that_opens_links_from_its_host() {
        let (mut state, request, _) = opening_state();
        assert_eq!(
            request.operation,
            ForgeOperation::Open {
                url: "https://github.com/octo/proofread/pull/12".to_owned(),
                pinned: None,
            }
        );
        assert!(
            !state.request_reviews("github"),
            "a provider that did not declare listing is never asked to list"
        );
        assert_eq!(
            state.request_open("https://example.com/a/b/pull/1"),
            Err("No installed provider opens links from example.com.".to_owned())
        );
        for bad in ["not a url", "ftp://github.com/a", "github.com/octo"] {
            assert!(
                state.request_open(bad).is_err(),
                "{bad} is not a web address"
            );
        }
        assert!(
            state
                .request_open("HTTPS://GitHub.com/octo/proofread/pull/1")
                .is_ok()
        );
    }

    #[test]
    fn a_fetch_carries_the_credential_only_on_the_host_side() {
        let (mut state, request, token) = opening_state();
        let (operation, responses) = state.request_payload(&request);
        assert_eq!(
            operation,
            r#"{"kind":"open","url":"https://github.com/octo/proofread/pull/12"}"#
        );
        assert_eq!(responses, "[]");

        state.connect_account("github", "ghp_hostsecret").unwrap();
        let job = state
            .begin_fetch(
                token,
                request.generation(),
                "github",
                vec![ProviderRequest {
                    id: "pull".to_owned(),
                    path: "/repos/octo/proofread/pulls/12".to_owned(),
                    accept: None,
                    body: BodyUse::Text,
                }],
            )
            .expect("the current request may fetch");
        assert_eq!(job.base, "https://api.github.com");
        assert_eq!(
            job.token.as_ref().map(Secret::expose),
            Some("ghp_hostsecret")
        );
        assert!(
            state
                .begin_fetch(token, request.generation(), "github", vec![])
                .is_none(),
            "one fetch is in flight at a time"
        );

        let answered = state.finish_fetch(
            request.generation(),
            Ok(vec![ProviderResponse {
                id: "pull".to_owned(),
                status: 200,
                authenticated: true,
                body_use: BodyUse::Text,
                body: Some(br#"{"title":"T"}"#.to_vec()),
                link: None,
            }]),
        );
        assert!(answered);
        let (_, responses) = state.request_payload(&request);
        assert!(
            !responses.contains("hostsecret"),
            "nothing the plugin receives contains the token: {responses}"
        );
        assert!(responses.contains(r#""authenticated":true"#));
        assert!(responses.contains(r#""text":"{\"title\":\"T\"}""#));
    }

    #[test]
    fn a_newer_review_waits_beside_the_one_shown_and_a_stale_answer_never_lands() {
        let (mut state, request, token) = opening_state();
        let set = || {
            ReviewSet::new(
                ReviewSource::new(
                    ReviewSourceId::new("forge/github"),
                    "GitHub",
                    SourceProvenance::Extension,
                ),
                Vec::new(),
            )
        };
        assert!(state.store_result(token, request.generation(), "github", set()));
        let shown = state.reviews().cloned();
        let pinned = PinnedRevisions::new("aaa", "bbb").unwrap();
        assert!(state.request_update(pinned.clone()));
        let first = state.update_job.as_ref().unwrap().request.generation;
        assert_eq!(state.update_state(), Some(&ForgeUpdate::Reading));
        assert_eq!(
            state.reviews().cloned(),
            shown,
            "the review on screen is untouched"
        );

        assert!(
            !state.store_staged(token, first + 100, "github", set()),
            "an answer for another request is dropped"
        );
        assert!(
            !state.store_staged(token + 1, first, "github", set()),
            "an answer from another load is dropped"
        );
        // Asking again supersedes the earlier read: its late answer is dropped.
        assert!(state.request_update(pinned));
        assert!(!state.store_staged(token, first, "github", set()));
        let second = state.update_job.as_ref().unwrap().request.generation;
        assert!(state.store_staged(token, second, "github", set()));
        assert_eq!(state.update_state(), Some(&ForgeUpdate::Ready));
        assert_eq!(
            state.reviews().cloned(),
            shown,
            "reading the newer review does not replace the one on screen"
        );

        // Letting go drops what was read; opening something else drops it too.
        state.cancel_update();
        assert!(state.staged_reviews().is_none() && state.update_state().is_none());
        assert!(state.request_update(PinnedRevisions::new("ccc", "ddd").unwrap()));
        state
            .request_open("https://github.com/octo/proofread/pull/13")
            .unwrap();
        assert!(
            state.update_state().is_none(),
            "another open forgets the update"
        );
        assert!(state.revision_check().is_none());
    }

    #[test]
    fn a_provider_that_does_not_say_where_a_review_is_now_is_not_asked() {
        let (mut state, _, _) = opening_state();
        assert!(!state.request_revision_check());
        assert_eq!(state.revision_check(), Some(&RevisionCheck::Unsupported));
        assert!(state.side_requests("github", 0).is_empty());
    }

    #[test]
    fn a_late_fetch_and_a_runaway_provider_are_refused() {
        let (mut state, request, token) = opening_state();
        let fetch = |id: &str| ProviderRequest {
            id: id.to_owned(),
            path: "/x".to_owned(),
            accept: None,
            body: BodyUse::Text,
        };
        state
            .begin_fetch(token, request.generation(), "github", vec![fetch("a")])
            .unwrap();
        assert!(
            !state.finish_fetch(request.generation() + 1, Ok(vec![])),
            "a result for another generation is dropped"
        );
        assert!(
            state
                .begin_fetch(token + 1, request.generation(), "github", vec![fetch("b")])
                .is_none(),
            "another load's token is refused"
        );
        for round in 0..exchange::MAX_ROUNDS {
            if round > 0 {
                state
                    .begin_fetch(
                        token,
                        request.generation(),
                        "github",
                        vec![fetch(&format!("r{round}"))],
                    )
                    .unwrap();
            }
            assert!(state.finish_fetch(request.generation(), Ok(vec![])));
        }
        assert!(
            state
                .begin_fetch(token, request.generation(), "github", vec![fetch("last")])
                .is_none()
        );
        assert!(
            state.error().unwrap_or_default().contains("did not finish"),
            "{:?}",
            state.error()
        );
    }

    #[test]
    fn an_unreachable_service_is_a_connection_failure_naming_the_provider() {
        let (mut state, request, token) = opening_state();
        state
            .begin_fetch(
                token,
                request.generation(),
                "github",
                vec![ProviderRequest {
                    id: "a".to_owned(),
                    path: "/x".to_owned(),
                    accept: None,
                    body: BodyUse::Text,
                }],
            )
            .unwrap();
        state.finish_fetch(
            request.generation(),
            Err(exchange::Unreachable(
                "the connection was refused".to_owned(),
            )),
        );
        let failure = state.failure().unwrap();
        assert_eq!(failure.kind(), ForgeFailureKind::Unreachable);
        assert_eq!(
            failure.message(),
            "Couldn't reach GitHub: the connection was refused."
        );
    }

    #[test]
    fn answers_are_reviews_a_fetch_or_a_typed_failure_for_the_current_request() {
        let (_state, request, _) = opening_state();
        let fetch = object(vec![
            ("schema", string(FETCH_SCHEMA)),
            ("request", number(request.generation() as f64)),
            ("provider", string("github")),
            (
                "requests",
                array(vec![object(vec![
                    ("id", string("pull")),
                    ("path", string("/repos/octo/proofread/pulls/12")),
                ])]),
            ),
        ]);
        assert!(matches!(
            translate_answer(&fetch, &request, &[]),
            Ok(Answer::Fetch(requests)) if requests.len() == 1
        ));

        let failure = |kind: &str, generation: f64| {
            object(vec![
                ("schema", string(FAILURE_SCHEMA)),
                ("request", number(generation)),
                ("provider", string("github")),
                ("kind", string(kind)),
                ("message", string("GitHub needs an account.")),
            ])
        };
        let current = request.generation() as f64;
        for (kind, expected) in [
            ("account-required", ForgeFailureKind::AccountRequired),
            ("account-rejected", ForgeFailureKind::AccountRejected),
            ("not-found", ForgeFailureKind::NotFound),
            ("unavailable", ForgeFailureKind::Unreachable),
            ("failed", ForgeFailureKind::Other),
        ] {
            match translate_answer(&failure(kind, current), &request, &[]) {
                Ok(Answer::Failure(failure)) => assert_eq!(failure.kind(), expected),
                _ => panic!("{kind} is a failure kind"),
            }
        }
        assert!(translate_answer(&failure("bogus", current), &request, &[]).is_err());
        assert!(
            translate_answer(&failure("not-found", current + 1.), &request, &[])
                .unwrap_err()
                .contains("generation"),
            "an answer for another generation is refused"
        );
    }

    fn content_response(id: &str, status: u16, body: Option<Vec<u8>>) -> ProviderResponse {
        ProviderResponse {
            id: id.to_owned(),
            status,
            authenticated: false,
            body_use: BodyUse::Content,
            body,
            link: None,
        }
    }

    #[test]
    fn a_renamed_file_names_the_path_it_had_before() {
        let (_state, request, _) = opening_state();
        let by_ref = |id: &str| object(vec![("response", string(id))]);
        let renamed = |previous: Option<&str>| {
            let mut fields = vec![
                ("path", string("src/new.rs")),
                ("original", by_ref("o0")),
                ("modified", by_ref("m0")),
            ];
            if let Some(previous) = previous {
                fields.push(("original_path", string(previous)));
            }
            result(
                &request,
                vec![review(
                    "octo/proofread#12",
                    vec![comparison("pull", vec![object(fields)])],
                )],
            )
        };
        let responses = vec![
            content_response("o0", 200, Some(b"same\n".to_vec())),
            content_response("m0", 200, Some(b"same\n".to_vec())),
        ];

        let set = translate_reviews(&renamed(Some("src/old.rs")), &request, &responses)
            .expect("a rename names both paths");
        let file = &set.reviews()[0].comparisons()[0].files()[0];
        assert_eq!(file.status(), proofread_review::FileStatus::Renamed);
        assert_eq!(file.original().version().unwrap().path(), "src/old.rs");
        assert_eq!(file.modified().version().unwrap().path(), "src/new.rs");

        let set = translate_reviews(&renamed(None), &request, &responses)
            .expect("a file with no previous path is an ordinary modification");
        let file = &set.reviews()[0].comparisons()[0].files()[0];
        assert_eq!(file.status(), proofread_review::FileStatus::Modified);
    }

    #[test]
    fn a_file_side_may_refer_to_a_response_the_host_fetched() {
        let (_state, request, _) = opening_state();
        let by_ref = |id: &str| object(vec![("response", string(id))]);
        let review = |original: ComponentDataValue, modified: ComponentDataValue| {
            result(
                &request,
                vec![review(
                    "octo/proofread#12",
                    vec![comparison(
                        "pull",
                        vec![file("src/lib.rs", original, modified)],
                    )],
                )],
            )
        };
        let responses = vec![
            content_response("o0", 200, Some(b"fn old() {}\n".to_vec())),
            content_response("m0", 200, Some(vec![0xff, 0xfe, 0x00])),
            content_response("big", 200, Some(vec![b'a'; MAX_SIDE_BYTES + 1])),
            content_response("gone", 404, Some(b"{}".to_vec())),
            content_response("huge", 200, None),
        ];
        let set = translate_reviews(&review(by_ref("o0"), by_ref("m0")), &request, &responses)
            .expect("both sides resolve");
        let file = &set.reviews()[0].comparisons()[0].files()[0];
        let original = file.original().version().expect("original").content();
        assert_eq!(original.as_text(), Some("fn old() {}\n"));
        let modified = file.modified().version().expect("modified").content();
        assert_eq!(modified.media_type(), "application/octet-stream");

        let set = translate_reviews(
            &review(ComponentDataValue::Null, by_ref("big")),
            &request,
            &responses,
        )
        .expect("an oversized side is described, not refused");
        let file = &set.reviews()[0].comparisons()[0].files()[0];
        let unloaded = file.modified().version().expect("modified").content();
        assert!(
            unloaded.as_unloaded().is_some(),
            "a side over the limit is described as not loaded"
        );

        for (value, expected) in [
            (by_ref("nope"), "never made"),
            (by_ref("gone"), "status 404"),
        ] {
            let error = translate_reviews(
                &review(ComponentDataValue::Null, value),
                &request,
                &responses,
            )
            .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        let text_request = vec![ProviderResponse {
            body_use: BodyUse::Text,
            ..content_response("t", 200, Some(b"x".to_vec()))
        }];
        assert!(
            translate_reviews(
                &review(ComponentDataValue::Null, by_ref("t")),
                &request,
                &text_request
            )
            .unwrap_err()
            .contains("requested as text")
        );
    }

    #[test]
    fn a_review_carries_its_description_and_named_revisions() {
        let (_state, request, _) = opening_state();
        let mut review = review("octo/proofread#12", vec![]);
        let ComponentDataValue::Object(fields) = &mut review else {
            unreachable!()
        };
        fields.push(("description".to_owned(), string("Why.\r\n\r\nMore.")));
        fields.push((
            "revisions".to_owned(),
            array(vec![object(vec![
                ("role", string("Head")),
                ("name", string("topic")),
                ("id", string("9f8e7d6c5b4a39281706f5e4d3c2b1a099887766")),
            ])]),
        ));
        let set = translate_result(&result(&request, vec![review]), &request).unwrap();
        let metadata = set.reviews()[0].metadata();
        assert_eq!(metadata.description(), "Why.\n\nMore.");
        assert_eq!(metadata.revisions()[0].role(), "Head");
        assert_eq!(
            metadata.revisions()[0].revision().id(),
            "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766"
        );
    }
    fn with_modes(
        file: ComponentDataValue,
        extra: Vec<(&str, ComponentDataValue)>,
    ) -> ComponentDataValue {
        let ComponentDataValue::Object(mut fields) = file else {
            unreachable!("a file is an object")
        };
        fields.extend(
            extra
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value)),
        );
        ComponentDataValue::Object(fields)
    }

    fn translate_one_file(file: ComponentDataValue) -> Result<Comparison, String> {
        let (_state, request) = request();
        let value = result(
            &request,
            vec![review(
                "octo/proofread#12",
                vec![comparison("c", vec![file])],
            )],
        );
        translate_result(&value, &request).map(|set| set.reviews()[0].comparisons()[0].clone())
    }

    fn comparison_with_note(note: Option<ComponentDataValue>) -> Result<Comparison, String> {
        let (_state, request) = request();
        let mut value = comparison("c", vec![file("a.txt", text_side("a\n"), text_side("b\n"))]);
        if let (Some(note), ComponentDataValue::Object(fields)) = (note, &mut value) {
            fields.push(("files_note".to_owned(), note));
        }
        let value = result(&request, vec![review("octo/proofread#12", vec![value])]);
        translate_result(&value, &request).map(|set| set.reviews()[0].comparisons()[0].clone())
    }

    #[test]
    fn a_comparison_may_say_its_file_list_may_be_incomplete_in_a_bounded_note() {
        let said = "This file list may be cut off: the forge lists at most 300 files.";
        let comparison = comparison_with_note(Some(string(said))).expect("a note is optional");
        assert_eq!(comparison.files_note(), Some(said));
        assert_eq!(
            comparison_with_note(None).unwrap().files_note(),
            None,
            "a provider that says nothing claims nothing"
        );
        for bad in [
            string(""),
            string(&"x".repeat(301)),
            string("two\nlines"),
            number(3.),
        ] {
            let refused = comparison_with_note(Some(bad)).expect_err("a note is short text");
            assert!(refused.contains("files_note"), "{refused}");
        }
    }

    #[test]
    fn modes_a_provider_declares_name_a_mode_only_change_as_a_local_review_does() {
        let comparison = translate_one_file(with_modes(
            file("tool.sh", text_side("echo\n"), text_side("echo\n")),
            vec![
                ("original_mode", string("100644")),
                ("modified_mode", string("100755")),
            ],
        ))
        .expect("modes are optional file facts");
        let changed = &comparison.files()[0];
        assert_eq!(changed.original().version().unwrap().mode(), Some("100644"));
        assert_eq!(changed.modified().version().unwrap().mode(), Some("100755"));
        assert_eq!(changed.status(), proofread_review::FileStatus::ModeChanged);
        assert!(comparison.modes_known());
    }

    #[test]
    fn a_provider_that_declares_no_modes_leaves_them_unknown_and_invents_no_change() {
        let comparison =
            translate_one_file(file("tool.sh", text_side("echo\n"), text_side("echo\n")))
                .expect("older providers omit modes");
        let changed = &comparison.files()[0];
        assert_eq!(changed.original().version().unwrap().mode(), None);
        assert_eq!(changed.status(), proofread_review::FileStatus::Modified);
        assert!(!comparison.modes_known(), "no mode is known for this file");
    }

    #[test]
    fn a_mode_for_a_side_the_file_does_not_have_or_that_is_not_a_mode_is_refused() {
        let refused = translate_one_file(with_modes(
            file("new.sh", absent(), text_side("echo\n")),
            vec![("original_mode", string("100644"))],
        ))
        .expect_err("a missing side has no mode");
        assert!(refused.contains("original_mode"), "{refused}");
        for bad in ["", "rwx", "1007555555555555555555"] {
            let refused = translate_one_file(with_modes(
                file("a.sh", text_side("a\n"), text_side("a\n")),
                vec![("modified_mode", string(bad))],
            ))
            .expect_err("a mode is a short run of octal digits");
            assert!(refused.contains("modified_mode"), "{bad:?}: {refused}");
        }
    }
    /// A comparison that names where a side is read from when its file opens.
    fn with_later(comparison: ComponentDataValue) -> ComponentDataValue {
        let ComponentDataValue::Object(mut fields) = comparison else {
            unreachable!("a comparison is an object")
        };
        fields.push((
            "later".to_owned(),
            object(vec![
                ("original", string("/repos/o/r/contents/{path}?ref=aaa")),
                ("modified", string("/repos/o/r/contents/{path}?ref=bbb")),
                ("accept", string("application/vnd.github.raw+json")),
            ]),
        ));
        ComponentDataValue::Object(fields)
    }

    fn later_side(mode: Option<&str>, identity: Option<&str>) -> ComponentDataValue {
        let cell = |value: Option<&str>| value.map_or(absent(), string);
        array(vec![cell(mode), cell(identity)])
    }

    fn row(
        path: &str,
        original_path: Option<&str>,
        original: ComponentDataValue,
        modified: ComponentDataValue,
    ) -> ComponentDataValue {
        array(vec![
            string(path),
            original_path.map_or(absent(), string),
            original,
            modified,
        ])
    }

    fn translate_rows(rows: Vec<ComponentDataValue>) -> Result<Comparison, String> {
        let (_state, request) = request();
        let value = result(
            &request,
            vec![review(
                "octo/proofread#12",
                vec![with_later(comparison("c", rows))],
            )],
        );
        translate_result(&value, &request).map(|set| set.reviews()[0].comparisons()[0].clone())
    }

    #[test]
    fn a_compact_row_describes_a_file_whose_sides_are_read_when_it_is_opened() {
        let comparison = translate_rows(vec![row(
            "src/a b.rs",
            Some("src/old.rs"),
            later_side(Some("100644"), Some("abc123")),
            later_side(Some("100755"), Some("def456")),
        )])
        .expect("a row is a file");
        let file = &comparison.files()[0];
        let original = file.original().version().expect("an original side");
        let modified = file.modified().version().expect("a modified side");
        assert_eq!(
            (original.path(), modified.path()),
            ("src/old.rs", "src/a b.rs")
        );
        assert_eq!(
            (original.mode(), modified.mode()),
            (Some("100644"), Some("100755"))
        );
        assert_eq!(
            (original.identity(), modified.identity()),
            (Some("abc123"), Some("def456"))
        );
        let later = |version: &proofread_review::FileVersion| {
            version
                .content()
                .as_unloaded()
                .and_then(|unloaded| unloaded.later())
                .map(|later| (later.path().to_owned(), later.accept().map(str::to_owned)))
        };
        assert_eq!(
            later(original),
            Some((
                "/repos/o/r/contents/src/old.rs?ref=aaa".to_owned(),
                Some("application/vnd.github.raw+json".to_owned())
            )),
            "the original is read at the path it had"
        );
        assert_eq!(
            later(modified).map(|(path, _)| path),
            Some("/repos/o/r/contents/src/a%20b.rs?ref=bbb".to_owned()),
            "each segment of the path is encoded"
        );
    }

    #[test]
    fn a_mode_only_change_is_identified_among_files_not_read_yet() {
        let comparison = translate_rows(vec![
            row(
                "tool.sh",
                None,
                later_side(Some("100644"), Some("same")),
                later_side(Some("100755"), Some("same")),
            ),
            row(
                "edited.sh",
                None,
                later_side(Some("100644"), Some("one")),
                later_side(Some("100755"), Some("two")),
            ),
        ])
        .expect("rows");
        assert_eq!(
            comparison.files()[0].status(),
            proofread_review::FileStatus::ModeChanged,
            "equal blob identities and different modes"
        );
        assert_eq!(
            comparison.files()[1].status(),
            proofread_review::FileStatus::Modified,
            "different identities are an edit, not a mode-only change"
        );
        assert!(comparison.modes_known());
    }

    #[test]
    fn a_compact_row_that_breaks_the_contract_is_refused_with_its_place() {
        let side = || later_side(None, Some("abc"));
        for (rows, wanted) in [
            (
                vec![row("a.rs", None, later_side(None, None), side())],
                "identity",
            ),
            (
                vec![array(vec![string("a.rs"), absent(), side()])],
                "four values",
            ),
            (
                vec![row(
                    "a.rs",
                    None,
                    later_side(Some("rwx"), Some("abc")),
                    side(),
                )],
                "mode",
            ),
            (
                vec![row("a.rs", Some("a.rs"), absent(), absent())],
                "at least one side",
            ),
        ] {
            let refused = translate_rows(rows).expect_err("refused");
            assert!(refused.contains(wanted), "{wanted}: {refused}");
            assert!(refused.contains("file 0"), "{refused}");
        }
        // Without the comparison's own templates there is nowhere to read from.
        let (_state, request) = request();
        let value = result(
            &request,
            vec![review(
                "octo/proofread#12",
                vec![comparison(
                    "c",
                    vec![row("a.rs", None, absent(), later_side(None, Some("abc")))],
                )],
            )],
        );
        let refused = translate_result(&value, &request).expect_err("no templates");
        assert!(refused.contains("later"), "{refused}");
        // A template that is not a path of the provider's own API is refused.
        for template in [
            "//elsewhere/{path}",
            "/contents/{path}/{path}",
            "/contents/fixed",
        ] {
            let ComponentDataValue::Object(mut fields) =
                with_later(comparison("c", vec![row("a.rs", None, absent(), side())]))
            else {
                unreachable!()
            };
            for (name, value) in &mut fields {
                if name == "later" {
                    *value = object(vec![
                        ("original", string(template)),
                        ("modified", string(template)),
                    ]);
                }
            }
            let value = result(
                &request,
                vec![review(
                    "octo/proofread#12",
                    vec![ComponentDataValue::Object(fields)],
                )],
            );
            let refused = translate_result(&value, &request).expect_err("a bad template");
            assert!(refused.contains("later"), "{template}: {refused}");
        }
    }

    /// A state with an opened review of two read-later files.
    #[test]
    fn a_provider_that_lists_only_for_a_repository_is_not_a_source_to_browse() {
        let mut state = ForgeState::default();
        state.begin_load("dev.proofread.github");
        state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(vec![ForgeCapability::List]),
                    source: Some(false),
                    ..ProviderOptions::default()
                },
            )
            .expect("declared");
        state.finish_load("dev.proofread.github");
        assert!(!state.providers()[0].is_source());
        assert!(
            !state.request_reviews("github"),
            "the whole-source list is not asked of it"
        );
    }

    fn state_with_unread_files() -> (ForgeState, ComparisonId) {
        let mut state = ForgeState::default();
        state.begin_load("dev.proofread.fixture.comparison");
        let options = ProviderOptions {
            api_base: Some("https://api.example.test".to_owned()),
            ..ProviderOptions::default()
        };
        let token = state
            .register_provider("fixture-forge", "Fixture forge", options)
            .expect("declared");
        state.finish_load("dev.proofread.fixture.comparison");
        assert!(state.request_reviews("fixture-forge"));
        let request = state.request_for("fixture-forge").cloned().unwrap();
        let value = result(
            &request,
            vec![review(
                "octo/proofread#12",
                vec![with_later(comparison(
                    "c",
                    vec![
                        row(
                            "a.rs",
                            None,
                            later_side(None, Some("a1")),
                            later_side(None, Some("a2")),
                        ),
                        row("b.rs", None, absent(), later_side(None, Some("b2"))),
                    ],
                ))],
            )],
        );
        let set = translate_result(&value, &request).expect("rows");
        let comparison = set.reviews()[0].comparisons()[0].id().clone();
        assert!(state.store_result(token, request.generation(), "fixture-forge", set));
        (state, comparison)
    }

    fn body(id: &str, status: u16, text: &str) -> ProviderResponse {
        ProviderResponse {
            id: id.to_owned(),
            status,
            authenticated: false,
            body_use: BodyUse::Content,
            body: Some(text.as_bytes().to_vec()),
            link: None,
        }
    }

    #[test]
    fn a_files_content_is_read_once_when_asked_for_and_the_opened_review_then_holds_it() {
        let (mut state, comparison) = state_with_unread_files();
        let file = FileId::new("a.rs");
        let job = state
            .begin_file_read(&comparison, &file)
            .expect("two sides wait to be read");
        let paths: Vec<_> = job
            .requests
            .iter()
            .map(|r| (r.id.as_str(), r.path.as_str()))
            .collect();
        assert_eq!(
            paths,
            [
                ("original", "/repos/o/r/contents/a.rs?ref=aaa"),
                ("modified", "/repos/o/r/contents/a.rs?ref=bbb"),
            ]
        );
        assert!(job.requests.iter().all(|r| r.body == BodyUse::Content));
        assert!(
            state.begin_file_read(&comparison, &file).is_none(),
            "a read under way is not started twice"
        );
        assert!(state.file_is_being_read(&comparison, &file));

        let responses = vec![
            body("original", 200, "one\n"),
            body("modified", 200, "two\n"),
        ];
        assert!(state.finish_file_read(job.generation, Ok(responses)));
        let loaded = state.reviews().unwrap().comparison(&comparison).unwrap();
        let changed = loaded.file(&file).unwrap();
        assert_eq!(
            changed.original().version().unwrap().content().as_text(),
            Some("one\n")
        );
        assert_eq!(
            changed.modified().version().unwrap().content().as_text(),
            Some("two\n")
        );
        assert_eq!(
            changed.modified().version().unwrap().identity(),
            Some("a2"),
            "the identity the provider declared outlives the read"
        );
        assert!(
            loaded
                .file(&FileId::new("b.rs"))
                .unwrap()
                .modified()
                .version()
                .unwrap()
                .content()
                .as_unloaded()
                .is_some(),
            "no other file was read"
        );
        assert!(
            state.begin_file_read(&comparison, &file).is_none(),
            "nothing is left to read"
        );
    }

    #[test]
    fn a_file_the_forge_will_not_give_stays_unread_says_why_and_is_not_asked_again() {
        let (mut state, comparison) = state_with_unread_files();
        let file = FileId::new("b.rs");
        let job = state.begin_file_read(&comparison, &file).expect("a read");
        assert!(state.finish_file_read(job.generation, Ok(vec![body("modified", 404, "")])));
        let problem = state.file_problem(&comparison, &file).expect("a reason");
        assert!(
            problem.contains("b.rs") && problem.contains("HTTP 404"),
            "{problem}"
        );
        assert!(state.begin_file_read(&comparison, &file).is_none());
        let still = state
            .reviews()
            .unwrap()
            .comparison(&comparison)
            .unwrap()
            .file(&file)
            .unwrap();
        assert!(
            still
                .modified()
                .version()
                .unwrap()
                .content()
                .as_unloaded()
                .is_some()
        );
    }

    #[test]
    fn what_was_read_for_a_review_that_has_been_replaced_is_dropped() {
        let (mut state, comparison) = state_with_unread_files();
        let job = state
            .begin_file_read(&comparison, &FileId::new("a.rs"))
            .expect("a read");
        // Another review is requested while the read is under way.
        assert!(state.request_reviews("fixture-forge"));
        assert!(
            !state.finish_file_read(job.generation, Ok(vec![body("original", 200, "x")])),
            "nothing of the old review lands in the new one"
        );
        assert!(state.reviews().is_none());
    }

    /// The values in `value`, counted as the script runtime counts them: one for
    /// each value at every depth.
    fn values_in(value: &ComponentDataValue) -> usize {
        1 + match value {
            ComponentDataValue::Array(items) => items.iter().map(values_in).sum(),
            ComponentDataValue::Object(fields) => {
                fields.iter().map(|(_, value)| values_in(value)).sum()
            }
            _ => 0,
        }
    }

    #[test]
    fn a_review_set_is_read_up_to_the_runtimes_own_bound_on_one_answer_and_no_further() {
        let (_state, request) = request();
        // Rows of seven values (one side) and of nine (two sides), split over
        // two comparisons, add up to exactly the bound; a files note is one
        // more value.
        let answer = |sevens: usize, nines: usize, note: bool| {
            let rows: Vec<_> = (0..sevens + nines)
                .map(|index| {
                    let side = || later_side(None, Some(&format!("i{index}")));
                    let original = if index < sevens { absent() } else { side() };
                    row(&format!("f{index}.rs"), None, original, side())
                })
                .collect();
            let (first, second) = rows.split_at(rows.len() / 2);
            let ComponentDataValue::Object(mut second) =
                with_later(comparison("b", second.to_vec()))
            else {
                unreachable!("a comparison is an object")
            };
            if note {
                second.push((
                    "files_note".to_owned(),
                    string("Some files are not listed."),
                ));
            }
            result(
                &request,
                vec![review(
                    "octo/proofread#12",
                    vec![
                        with_later(comparison("a", first.to_vec())),
                        ComponentDataValue::Object(second),
                    ],
                )],
            )
        };
        let bound = proofread_forge_protocol::MAX_VALUES;
        let room = bound - values_in(&answer(0, 0, false));
        let nines = (0..=room / 9)
            .find(|nines| (room - 9 * nines).is_multiple_of(7))
            .expect("sevens and nines make up the room");
        let sevens = (room - 9 * nines) / 7;
        assert!(
            sevens + nines <= 2 * MAX_FILES,
            "both comparisons hold their rows"
        );

        let full = answer(sevens, nines, false);
        assert_eq!(values_in(&full), bound);
        match translate_answer(&full, &request, &[]) {
            Ok(Answer::Reviews(set)) => assert_eq!(
                set.reviews()[0]
                    .comparisons()
                    .iter()
                    .map(|comparison| comparison.files().len())
                    .sum::<usize>(),
                sevens + nines
            ),
            other => panic!("an answer at the bound is read: {other:?}"),
        }

        let past = answer(sevens, nines, true);
        assert_eq!(values_in(&past), bound + 1);
        let error = translate_answer(&past, &request, &[]).expect_err("one value too many");
        assert!(error.contains("4096 values"), "{error}");
    }
}
