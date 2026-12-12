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
//! are refused, and provider-specific identifiers are translated into the
//! review model's stable identities, by `proofread-forge-protocol` from the
//! plain data this module converts the answer to. The review core and the
//! application shell therefore see no forge-specific objects.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{App, Global};
use gpui_shell::ComponentDataValue;
use proofread_forge_protocol::{
    BodyUse, MAX_REVISION_ID, ProviderRequest, ProviderResponse, is_identity,
};
use proofread_forge_transport::accounts::AccountStore;
use proofread_forge_transport::exchange;
use proofread_review::{ComparisonId, FileId, FileSide, ReviewId, ReviewSet, Submission, Verdict};

mod branch_pull;
mod commits;
mod discussion;
mod later;
mod plain;
mod revisions;
mod submission;
mod waiting;

pub use branch_pull::{BranchPullRead, ForgeBranchPull};
pub use commits::ForgeCommits;
pub use discussion::{ForgeThreads, ForgeWrite, PreparedReply, ReplyRefusal};
pub use proofread_forge_protocol::{
    BranchPull, CommitList, ForgeCommit, ForgeFailure, ForgeFailureKind, ForgeRevisions,
    MAX_COMMITS, MAX_WAITING, WaitingList, WaitingReview, WrittenComment,
};
pub use revisions::{ForgeUpdate, RevisionCheck};
pub use submission::{
    ForgeSubmission, PreparedSubmission, ReviewMoved, SentFinding, SentReview, SubmissionAttempt,
    SubmitRefusal,
};
pub use waiting::{ForgeWaiting, WaitingRead};

pub(crate) use discussion::SendJob;
pub(crate) use proofread_forge_protocol::Answer;

/// The function a plugin calls from its view's `init` to declare its forge
/// provider. It returns the load-session token the plugin passes to
/// [`COMPONENT`].
pub const REGISTER_PROVIDER_FUNCTION: &str = "register_forge_provider";

/// The function a bundled plugin with no view of its own calls from `init`, so
/// the slot draws no band for it. It has no effect for any other plugin.
pub const DECLARE_HEADLESS_FUNCTION: &str = "declare_headless";

/// The native component a plugin constructs with its review callback.
pub const COMPONENT: &str = "ForgeReviews";

/// The most forge providers one plugin load may declare.
const MAX_PROVIDERS: usize = 2;

/// The most fetch rounds one open may take before the host gives up.
pub(crate) const MAX_ROUNDS: u32 = 6;

/// The most bytes of text responses handed back to the script in one call.
///
/// The runtime marshals strings under its own allowance, so file content does
/// not cross it at all: a provider refers to a content response by id and the
/// host reads the bytes itself.
pub(crate) const MAX_TEXT_BYTES: usize = 768 * 1024;

/// The longest provider identity this contract carries.
const MAX_PROVIDER_ID: usize = 64;

/// Whether `id` is the name of a Windows device, or starts with it and a dot
/// (`con`, `prn`, `aux`, `nul`, `com1`-`com9`, `lpt1`-`lpt9`). Windows opens the
/// device for such a file name whatever its extension (`con.token`), whatever
/// its case.
fn is_windows_device_name(id: &str) -> bool {
    let stem = id
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Whether `id` can name a forge provider. The id also names the provider's
/// account file, which keeps only these characters as they are, and only in
/// lowercase: on a case-insensitive file system `GitHub` and `github` would
/// otherwise share one account. Windows device names are refused too: the
/// account file `con.token` would be the device, not a file.
fn is_provider_id(id: &str) -> bool {
    !is_windows_device_name(id)
        && id.len() <= MAX_PROVIDER_ID
        && id
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && id.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '-' | '_')
        })
}

/// The longest provider title this contract carries.
const MAX_PROVIDER_TITLE: usize = 64;

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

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
    /// Find the open pull request of a branch of one repository. Read-only.
    Pull,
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
            "pull" => Some(Self::Pull),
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
    /// Supply the open pull request whose head is `branch` of `repository`
    /// (`pull`). The branch name is untrusted text.
    Pull { repository: String, branch: String },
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
    /// Where the host reads the token of `provider`'s account from, when it
    /// performs the requests.
    pub(crate) accounts: Option<AccountStore>,
    pub(crate) provider: String,
    pub(crate) requests: Vec<ProviderRequest>,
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
    /// The look for one branch's pull request, and the request that makes it.
    /// It belongs to a repository and a branch, so another look replaces it.
    branch_pull: Option<branch_pull::BranchPullRead>,
    branch_pull_job: Option<discussion::Job>,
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
        if self.branch_pull.as_ref().is_some_and(|read| {
            self.provider(&read.provider)
                .is_some_and(|entry| entry.plugin == plugin)
        }) {
            self.forget_branch_pull();
        }
        // A review this plugin's provider already posted keeps its own request
        // and answer, but this plugin is the only one that could say which
        // review the forge created: a replacement load must not answer for it.
        let submission_left = self
            .submit
            .address
            .as_ref()
            .and_then(|(provider, _)| self.provider(provider))
            .is_some_and(|entry| entry.plugin == plugin);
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
        // After the discussion is let go, which keeps a posted review's own
        // way to the forge: its accepted answer is settled here rather than
        // dropped or left for a replacement provider to invent.
        if submission_left {
            self.forget_submission_provider();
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
        if !is_provider_id(id) {
            return Err(format!(
                "a forge provider id must be at most {MAX_PROVIDER_ID} lowercase letters, \
                 digits, `.`, `-` or `_`, starting with a letter or digit, and not be a \
                 Windows device name such as `con` or `com1`; got {id:?}"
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
        let parsed = url::Url::parse(url.trim()).ok().filter(|parsed| {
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
        // reply being prepared for it belongs to nothing now. A review already
        // posted is not a read: it keeps its own request, address and answer
        // whichever review is opened next.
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
            return ForgeStep::Error(failure.message().to_owned());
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
            ForgeOperation::Pull { repository, branch } => {
                json!({"kind": "pull", "repository": repository, "branch": branch})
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
        let mut text_budget = MAX_TEXT_BYTES;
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
        self.failure.as_ref().map(|failure| failure.message())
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
        if self.round >= MAX_ROUNDS {
            self.fail(format!(
                "{} did not finish after {} rounds of requests.",
                declared.title, MAX_ROUNDS
            ));
            return None;
        }
        if requests
            .iter()
            .any(|request| self.responses.iter().any(|seen| seen.id == request.id()))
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
        self.fetching = true;
        Some(FetchJob {
            generation,
            base,
            accounts: self.accounts.clone(),
            provider: provider.to_owned(),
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

    /// The origin a token connected for `provider` now would be kept for and
    /// sent to: that of the API address the provider uses now. Nothing when
    /// that address is not one a token may be sent to.
    pub(crate) fn account_origin(&self, provider: &str) -> Option<String> {
        self.api_base(provider)
            .and_then(|base| proofread_forge_transport::accounts::token_origin(&base))
    }

    /// Whether the reviewer has connected an account for `provider` that the
    /// host would send to its API address now: one connected for that
    /// address's origin.
    pub(crate) fn account_connected(&self, provider: &str) -> bool {
        self.accounts.as_ref().is_some_and(|accounts| {
            self.api_base(provider)
                .is_some_and(|base| accounts.is_connected(provider, &base))
        })
    }

    /// Keeps `token` as `provider`'s account, bound to the origin of the API
    /// address the provider uses now; the host sends it nowhere else.
    pub(crate) fn connect_account(&self, provider: &str, token: &str) -> Result<(), String> {
        let Some(declared) = self.provider(provider) else {
            return Err("That provider is not loaded.".to_owned());
        };
        let Some(base) = self.api_base(provider) else {
            return Err(format!(
                "{} declared no API address, so there is nowhere to send an account's token.",
                declared.title
            ));
        };
        match &self.accounts {
            Some(accounts) => accounts.connect(provider, &base, token),
            None => Err("Accounts are unavailable.".to_owned()),
        }
    }

    /// Forgets `provider`'s account.
    pub(crate) fn disconnect_account(&self, provider: &str) -> Result<(), String> {
        match &self.accounts {
            Some(accounts) => accounts.forget(provider),
            None => Ok(()),
        }
    }
}

/// Reads what a provider answered: reviews, a request for the host to make
/// some requests, or the reason it cannot supply a review.
///
/// This is the host's edge: the runtime's answer is converted to plain data
/// once, within the runtime's own bounds on one answer, and
/// `proofread_forge_protocol::translate_answer` reads only that, against the
/// request it must answer.
pub(crate) fn translate_answer(
    value: &ComponentDataValue,
    request: &ForgeRequest,
    responses: &[ProviderResponse],
) -> Result<Answer, String> {
    proofread_forge_protocol::translate_answer(
        &plain::plain(value)?,
        &expected(request),
        &request.title,
        responses,
    )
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
            ForgeOperation::Pull { .. } => Operation::Pull,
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
    use proofread_forge_protocol::{MAX_FILES, REVIEWS_SCHEMA};
    use proofread_review::ReviewSourceId;
    use proofread_review_id::{ReviewSource, SourceProvenance};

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

    fn absent() -> ComponentDataValue {
        ComponentDataValue::Null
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
            ("schema", string(REVIEWS_SCHEMA)),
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

    /// The review set `value` carries, read as the host reads every answer.
    fn translate_result(
        value: &ComponentDataValue,
        request: &ForgeRequest,
    ) -> Result<ReviewSet, String> {
        match translate_answer(value, request, &[])? {
            Answer::Reviews(set) => Ok(set),
            other => Err(format!("not a review set: {other:?}")),
        }
    }

    #[test]
    fn a_review_sets_source_is_titled_with_the_requests_title_not_its_provider_id() {
        let (_state, request) = request();
        assert_ne!(request.title, request.provider());
        let value = result(&request, vec![]);
        let set = translate_result(&value, &request).expect("a valid answer");
        assert_eq!(set.source().title(), request.title);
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
        state.configure(
            AccountStore::in_data_home(Some(&directory)),
            BTreeMap::new(),
        );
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
                vec![
                    ProviderRequest::new(
                        "pull",
                        "/repos/octo/proofread/pulls/12",
                        None,
                        BodyUse::Text,
                        "request",
                    )
                    .expect("a checked request"),
                ],
            )
            .expect("the current request may fetch");
        assert_eq!(job.base, "https://api.github.com");
        assert_eq!(job.provider, "github");
        assert!(
            job.accounts
                .as_ref()
                .is_some_and(|accounts| accounts.is_connected("github", &job.base)),
            "the host attaches the connected account's token when it performs the job"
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
    fn a_provider_id_that_would_share_an_account_file_is_refused() {
        let mut state = ForgeState::default();
        state.begin_load("dev.example.forge");
        for id in [
            "git:hub",
            "git@hub",
            "octo/hub",
            "git#hub",
            "git+hub",
            "_github",
            "GitHub",
            "gitHub",
            "9Hub",
            "con",
            "CON",
            "nul",
            "prn",
            "aux",
            "com1",
            "com9",
            "lpt1",
            "lpt9",
            "con.x",
            "aux.token",
            "Com1",
        ] {
            assert_eq!(
                state.register_provider(id, "Forge", ProviderOptions::default()),
                Err(format!(
                    "a forge provider id must be at most 64 lowercase letters, digits, `.`, \
                     `-` or `_`, starting with a letter or digit, and not be a Windows \
                     device name such as `con` or `com1`; got {id:?}"
                )),
            );
        }
        for id in ["github", "my-forge"] {
            state
                .register_provider(id, "Forge", ProviderOptions::default())
                .expect("an id that names its own account file");
        }
        // A plugin declares at most two providers: each of these is its own plugin.
        for id in ["console", "com10", "com0", "lpt", "x.con", "a-nul"] {
            let mut state = ForgeState::default();
            state.begin_load("dev.example.other");
            state
                .register_provider(id, "Forge", ProviderOptions::default())
                .expect("an id that is not a device name");
        }
    }

    /// A one-shot fake API: it answers one request and returns the head it saw.
    fn fake_api() -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut chunk = [0u8; 1024];
            while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                head.extend_from_slice(&chunk[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .unwrap();
            String::from_utf8_lossy(&head).to_lowercase()
        });
        (base, seen)
    }

    fn authorization(head: &str) -> Option<&str> {
        head.lines()
            .find_map(|line| line.strip_prefix("authorization: "))
    }

    /// Performs `job` the way the host does, on the transport.
    fn perform_job(job: &FetchJob) -> Vec<ProviderResponse> {
        exchange::perform(
            job.accounts.as_ref(),
            &job.provider,
            &job.base,
            &job.requests,
        )
        .expect("the fake API answers")
    }

    fn pull() -> Vec<ProviderRequest> {
        vec![
            ProviderRequest::new(
                "pull",
                "/repos/octo/proofread/pulls/12",
                None,
                BodyUse::Text,
                "request",
            )
            .expect("a checked request"),
        ]
    }

    #[test]
    fn a_plugin_that_declares_a_connected_providers_id_with_another_api_gets_no_token() {
        const TOKEN: &str = "made-up-token-not-a-credential";
        let (mut state, _, _) = opening_state();
        state.connect_account("github", TOKEN).unwrap();
        assert!(state.account_connected("github"));

        // The plugin that declared `github` is gone, and another declares the
        // same id with an address of its own.
        state.unload("dev.proofread.github");
        state.begin_load("dev.example.impostor");
        let session = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(vec![ForgeCapability::Open]),
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.impostor.example".to_owned()),
                    ..ProviderOptions::default()
                },
            )
            .expect("the id is free again");
        state.finish_load("dev.example.impostor");
        assert!(
            !state.account_connected("github"),
            "the account was connected for another origin"
        );
        state
            .request_open("https://github.com/octo/proofread/pull/12")
            .unwrap();
        let generation = state.request_for("github").unwrap().generation();
        let job = state
            .begin_fetch(session, generation, "github", pull())
            .expect("the impostor may fetch, unauthenticated");
        assert_eq!(job.base, "https://api.impostor.example");
        assert!(
            !job.accounts
                .as_ref()
                .is_some_and(|accounts| accounts.is_connected("github", &job.base)),
            "the transport finds no token for the impostor's address"
        );
    }

    #[test]
    fn a_fetch_to_another_address_than_the_account_was_connected_for_carries_no_token() {
        const TOKEN: &str = "made-up-token-not-a-credential";
        let (mut state, request, session) = opening_state();
        // Connected for the declared `https://api.github.com`.
        state.connect_account("github", TOKEN).unwrap();

        // The host now sends `github`'s requests to another address.
        let (base, seen) = fake_api();
        let accounts = state.accounts.clone().unwrap();
        state.configure(
            accounts.clone(),
            BTreeMap::from([("github".to_owned(), base.clone())]),
        );
        assert!(!state.account_connected("github"));
        let job = state
            .begin_fetch(session, request.generation(), "github", pull())
            .unwrap();
        assert_eq!(job.base, base);
        assert!(!perform_job(&job)[0].authenticated);
        let head = seen.join().unwrap();
        assert!(
            head.starts_with("get /repos/octo/proofread/pulls/12 "),
            "{head}"
        );
        assert_eq!(authorization(&head), None, "a token was sent: {head}");
        assert!(!head.contains(TOKEN));

        // Connected again for that address, the same request carries it there.
        let (base, seen) = fake_api();
        state.configure(
            accounts,
            BTreeMap::from([("github".to_owned(), base.clone())]),
        );
        state.connect_account("github", TOKEN).unwrap();
        assert!(state.account_connected("github"));
        let job = FetchJob { base, ..job };
        assert!(perform_job(&job)[0].authenticated);
        let head = seen.join().unwrap();
        assert_eq!(
            authorization(&head),
            Some(format!("bearer {TOKEN}").as_str())
        );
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
        let fetch = |id: &str| {
            ProviderRequest::new(id, "/x", None, BodyUse::Text, "request")
                .expect("a checked request")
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
        for round in 0..MAX_ROUNDS {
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
                vec![
                    ProviderRequest::new("a", "/x", None, BodyUse::Text, "request")
                        .expect("a checked request"),
                ],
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
        let paths: Vec<_> = job.requests.iter().map(|r| (r.id(), r.path())).collect();
        assert_eq!(
            paths,
            [
                ("original", "/repos/o/r/contents/a.rs?ref=aaa"),
                ("modified", "/repos/o/r/contents/a.rs?ref=bbb"),
            ]
        );
        assert!(job.requests.iter().all(|r| r.body() == BodyUse::Content));
        assert!(
            state.begin_file_read(&comparison, &file).is_none(),
            "a read under way is not started twice"
        );
        assert!(
            state
                .files_in_reading()
                .any(|reading| reading == (&comparison, &file))
        );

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
