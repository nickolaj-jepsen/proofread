//! Reading a review's existing discussion, and replying to a thread in it.
//!
//! Two more provider operations ride on the same contract as opening a review,
//! and the same rules hold: the provider cannot reach the network and never
//! sees an account token.
//!
//! - **`threads`** is read-only. The provider answers with fetches (the host
//!   makes them, with the account when there is one) and finally with a
//!   `proofread.forge-threads/1` discussion: threads at their locations, and
//!   the conversation around them.
//! - **`reply`** is the first operation that writes, and a provider can never
//!   cause a send by itself. It *prepares* a reply: it answers with
//!   `proofread.forge-write/1`, a description of exactly one request. The host
//!   validates it, shows the reviewer where it goes and what it says, and only
//!   the reviewer's confirmation makes the host send it, once. What the forge
//!   answered is then handed back to the provider as a `written` operation so it
//!   can say what was created (`proofread.forge-comment/1`).
//!
//! # Wire shapes
//!
//! A comment is `{id, author, created_at, body, url?}`: text exactly as
//! written, never interpreted.
//!
//! `proofread.forge-threads/1`:
//! `{schema, request, provider, threads: [{root, location, comments}],
//! conversation: [{kind, state?, id, author, created_at, body, url?}],
//! truncated: {threads, conversation, summaries}}` where `location` is
//! `{kind: "file", path}` or `{kind: "line", path, current, original}`; a line
//! anchor is `{side: "original" | "modified", line, revision}` and `current` is
//! `null` when the forge no longer places the thread on a line. `kind` of a
//! conversation item is `comment` or `summary` (with its `state`).
//!
//! `proofread.forge-write/1`:
//! `{schema, request, provider, write: {method: "POST", path, body, accept?,
//! destination, account?}}`. `path` is origin-relative to the provider's own API
//! address and has no query; `body` is a JSON object. When the operation
//! carried text the reviewer wrote, that text must appear unchanged as a string
//! in `body`, so a provider cannot show one thing and send another.
//!
//! `proofread.forge-comment/1`: `{schema, request, provider, comment}`.
//!
//! A third write, **`submit`**, sends a review: selected findings, a summary and
//! a verdict. It uses the same `proofread.forge-write/1` answer with a stricter
//! reading of `body`, answers the created review with
//! `proofread.forge-submitted/1`, and declares the verdicts it supports beside
//! the operation. See the `submission` module for its wire shapes, validation
//! and bounds.

use proofread_review::{
    ConversationItem, ConversationKind, LineAnchor, MAX_CONVERSATION, MAX_THREAD_COMMENTS,
    MAX_THREADS, SharedThread, Side, ThreadComment, ThreadId, ThreadLocation, ThreadSet,
    Truncation,
};

use super::commits::ForgeCommits;
use super::*;

/// The schema of a provider's answer with the discussion of a review.
pub(crate) const THREADS_SCHEMA: &str = "proofread.forge-threads/1";

/// The schema of a provider's answer that prepares one write.
pub(crate) const WRITE_SCHEMA: &str = "proofread.forge-write/1";

/// The schema of a provider's answer that describes a created comment.
pub(crate) const COMMENT_SCHEMA: &str = "proofread.forge-comment/1";

/// The longest comment body the host accepts, in characters.
const MAX_BODY: usize = 8_000;

const MAX_AUTHOR: usize = 100;
const MAX_TIME: usize = 40;
const MAX_COMMENT_ID: usize = 40;
const MAX_URL: usize = 300;
const MAX_LINE: f64 = 10_000_000.;
const MAX_WRITE_BODY: usize = 20_000;
const MAX_DESTINATION: usize = 300;

/// The discussion of the opened review, as far as it is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeThreads {
    /// The provider does not read discussions, so nothing is known.
    Unsupported,
    /// The discussion is being fetched.
    Loading,
    /// The discussion as fetched.
    Loaded(ThreadSet),
    /// The discussion could not be fetched, and why.
    Failed(ForgeFailure),
}

/// A reply the provider prepared, for the reviewer to confirm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedReply {
    thread: ThreadId,
    text: String,
    destination: String,
    account: Option<String>,
    method: String,
    api: String,
    path: String,
    body: String,
    accept: Option<String>,
}

impl PreparedReply {
    /// The thread it answers.
    pub fn thread(&self) -> &ThreadId {
        &self.thread
    }

    /// The reply's text, exactly as the reviewer wrote it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where the provider says it goes, in its own words.
    pub fn destination(&self) -> &str {
        &self.destination
    }

    /// The account the forge says the reply will be posted as.
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    /// The method of the one request that will be made.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// The API address the request goes to, as the host resolved it.
    pub fn api(&self) -> &str {
        &self.api
    }

    /// The path of the one request that will be made.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The JSON body of the one request that will be made.
    pub fn body(&self) -> &str {
        &self.body
    }
}

/// Where a reply stands, from preparing it to knowing what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeWrite {
    /// The provider is preparing the request.
    Preparing { thread: ThreadId },
    /// The provider could not prepare it, so nothing was or will be sent.
    PrepareFailed {
        thread: ThreadId,
        failure: ForgeFailure,
    },
    /// Prepared and waiting for the reviewer: nothing has been sent.
    Confirm(PreparedReply),
    /// Confirmed; the request is on its way.
    Sending { thread: ThreadId },
    /// The forge accepted it. `comment` is what it created, when it could be
    /// read back.
    Accepted {
        thread: ThreadId,
        comment: Option<ThreadComment>,
    },
    /// The forge answered and did not accept it.
    NotPosted { thread: ThreadId, why: String },
    /// There was no answer: whether the forge received it is not known.
    Unknown { thread: ThreadId, why: String },
}

impl ForgeWrite {
    /// The thread this write is about.
    pub fn thread(&self) -> &ThreadId {
        match self {
            Self::Preparing { thread }
            | Self::PrepareFailed { thread, .. }
            | Self::Sending { thread }
            | Self::Accepted { thread, .. }
            | Self::NotPosted { thread, .. }
            | Self::Unknown { thread, .. } => thread,
            Self::Confirm(prepared) => &prepared.thread,
        }
    }
}

/// A write the provider described, validated.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PreparedWrite {
    /// The review request it carries, read back from the request itself, when
    /// the operation was a submission.
    pub(super) review: Option<super::submission::ReviewWrite>,
    pub(crate) path: String,
    pub(crate) body: serde_json::Value,
    pub(crate) accept: Option<String>,
    pub(crate) destination: String,
    pub(crate) account: Option<String>,
}

/// One secondary request in flight: its request, what the host fetched for it,
/// and where it is.
#[derive(Clone, Debug)]
pub(crate) struct Job {
    pub(crate) request: ForgeRequest,
    pub(crate) responses: Vec<ProviderResponse>,
    pub(crate) round: u32,
    pub(crate) fetching: bool,
    /// The provider has answered; nothing is left to ask.
    pub(crate) answered: bool,
}

impl Job {
    pub(super) fn new(request: ForgeRequest, responses: Vec<ProviderResponse>) -> Self {
        Self {
            request,
            responses,
            round: 0,
            fetching: false,
            answered: false,
        }
    }
}

/// The request the host makes once the reviewer confirmed a reply.
pub(crate) struct SendJob {
    pub(crate) generation: u64,
    pub(crate) base: String,
    pub(crate) token: Option<Secret>,
    pub(crate) request: exchange::WriteRequest,
}

/// Which slot a generation belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Threads,
    Write,
    /// Where the opened review is now.
    Revisions,
    /// A newer revision of the opened review, read to replace it.
    Update,
    /// The review being submitted.
    Submit,
    /// The commits of the opened review.
    Commits,
    /// The reviews waiting for the reviewer in the open repository.
    Waiting,
}

// ---------------------------------------------------------------------------
// Translation
// ---------------------------------------------------------------------------

pub(super) fn flag(value: &ComponentDataValue, name: &str) -> Result<bool, String> {
    match value {
        ComponentDataValue::Boolean(flag) => Ok(*flag),
        other => Err(format!(
            "`{name}` must be a boolean, got {}",
            describe(other)
        )),
    }
}

/// Printable text that may span lines, as a comment body does.
pub(super) fn body_text(value: &ComponentDataValue, at: &str) -> Result<String, String> {
    let value = as_string(value, &format!("{at} body"))?;
    if value.chars().count() > MAX_BODY
        || value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t' | '\r'))
    {
        return Err(format!(
            "{at} body must be text of at most {MAX_BODY} characters with no control characters"
        ));
    }
    Ok(value.replace("\r\n", "\n"))
}

fn short_text(
    fields: &[(String, ComponentDataValue)],
    name: &str,
    at: &str,
    max: usize,
) -> Result<String, String> {
    let value = as_string(field(fields, name, at)?, &format!("{at} {name}"))?;
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable string"
        ));
    }
    Ok(value.to_owned())
}

fn comment_from(
    fields: &[(String, ComponentDataValue)],
    at: &str,
) -> Result<ThreadComment, String> {
    let url = match optional(fields, "url") {
        None => None,
        Some(value) => {
            let url = as_string(value, &format!("{at} url"))?;
            if url.chars().count() > MAX_URL
                || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err(format!("{at} url must be a plain address"));
            }
            Some(url.to_owned())
        }
    };
    Ok(ThreadComment::new(
        short_text(fields, "id", at, MAX_COMMENT_ID)?,
        short_text(fields, "author", at, MAX_AUTHOR)?,
        short_text(fields, "created_at", at, MAX_TIME)?,
        body_text(field(fields, "body", at)?, at)?,
        url,
    ))
}

fn anchor(value: &ComponentDataValue, at: &str) -> Result<LineAnchor, String> {
    let fields = as_object(value, at)?;
    only(fields, &["side", "line", "revision"], at)?;
    let side = match as_string(field(fields, "side", at)?, "side")? {
        "original" => Side::Original,
        "modified" => Side::Modified,
        other => {
            return Err(format!(
                "{at} side must be `original` or `modified`, got {other:?}"
            ));
        }
    };
    let line = match field(fields, "line", at)? {
        ComponentDataValue::Number(line)
            if line.is_finite() && line.fract() == 0. && *line >= 1. && *line <= MAX_LINE =>
        {
            *line as usize
        }
        other => {
            return Err(format!(
                "{at} line must be a whole line number from 1, got {}",
                describe(other)
            ));
        }
    };
    let revision = identity(
        field(fields, "revision", at)?,
        "revision",
        at,
        MAX_REVISION_ID,
    )?;
    Ok(LineAnchor::new(side, line, revision))
}

fn location(value: &ComponentDataValue, at: &str) -> Result<ThreadLocation, String> {
    let fields = as_object(value, at)?;
    let path = |fields: &[(String, ComponentDataValue)]| short_text(fields, "path", at, MAX_PATH);
    match as_string(field(fields, "kind", at)?, "kind")? {
        "file" => {
            only(fields, &["kind", "path"], at)?;
            Ok(ThreadLocation::File {
                path: path(fields)?,
            })
        }
        "line" => {
            only(fields, &["kind", "path", "current", "original"], at)?;
            let current = match optional(fields, "current") {
                None => None,
                Some(value) => Some(anchor(value, &format!("{at} current"))?),
            };
            Ok(ThreadLocation::Line {
                path: path(fields)?,
                current,
                original: anchor(field(fields, "original", at)?, &format!("{at} original"))?,
            })
        }
        other => Err(format!("{at} kind must be `line` or `file`, got {other:?}")),
    }
}

/// Reads a provider's discussion answer.
pub(crate) fn translate_threads(
    value: &ComponentDataValue,
    request: &ForgeRequest,
) -> Result<Answer, String> {
    let at = "the discussion";
    let fields = as_object(value, at)?;
    only(
        fields,
        &[
            "schema",
            "request",
            "provider",
            "threads",
            "conversation",
            "truncated",
        ],
        at,
    )?;
    echo(fields, request, at)?;
    let ForgeOperation::Threads { review, .. } = &request.operation else {
        return Err("a discussion answers only a request for one".to_owned());
    };
    let items = as_array(field(fields, "threads", at)?, "threads")?;
    if items.len() > MAX_THREADS {
        return Err(format!(
            "the discussion carries {} threads; at most {MAX_THREADS} are accepted",
            items.len()
        ));
    }
    let mut threads: Vec<SharedThread> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("thread {index}");
        let fields = as_object(item, &at)?;
        only(fields, &["root", "location", "comments"], &at)?;
        let root = short_text(fields, "root", &at, MAX_COMMENT_ID)?;
        let id = ThreadId::new(&request.provider, &root);
        if threads.iter().any(|thread| thread.id() == &id) {
            return Err(format!("{at} repeats the thread `{root}`"));
        }
        let location = location(field(fields, "location", &at)?, &format!("{at} location"))?;
        let comments = as_array(field(fields, "comments", &at)?, "comments")?;
        if comments.is_empty() || comments.len() > MAX_THREAD_COMMENTS {
            return Err(format!(
                "{at} must carry from 1 to {MAX_THREAD_COMMENTS} comments"
            ));
        }
        let comments = comments
            .iter()
            .enumerate()
            .map(|(number, comment)| {
                let at = format!("{at} comment {number}");
                comment_from(as_object(comment, &at)?, &at)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if comments[0].id() != root {
            return Err(format!("{at} does not begin with its root comment"));
        }
        threads.push(
            SharedThread::new(id, location, comments)
                .ok_or_else(|| format!("{at} has no comments"))?,
        );
    }

    let items = as_array(field(fields, "conversation", at)?, "conversation")?;
    if items.len() > MAX_CONVERSATION {
        return Err(format!(
            "the conversation carries {} items; at most {MAX_CONVERSATION} are accepted",
            items.len()
        ));
    }
    let mut conversation = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("conversation item {index}");
        let fields = as_object(item, &at)?;
        only(
            fields,
            &["kind", "state", "id", "author", "created_at", "body", "url"],
            &at,
        )?;
        let kind = match as_string(field(fields, "kind", &at)?, "kind")? {
            "comment" => ConversationKind::Comment,
            "summary" => ConversationKind::Summary {
                state: short_text(fields, "state", &at, 40)?,
            },
            other => {
                return Err(format!(
                    "{at} kind must be `comment` or `summary`, got {other:?}"
                ));
            }
        };
        conversation.push(ConversationItem::new(kind, comment_from(fields, &at)?));
    }

    let cut = as_object(field(fields, "truncated", at)?, "truncated")?;
    only(cut, &["threads", "conversation", "summaries"], "truncated")?;
    let truncated = Truncation {
        threads: flag(field(cut, "threads", "truncated")?, "threads")?,
        conversation: flag(field(cut, "conversation", "truncated")?, "conversation")?,
        summaries: flag(field(cut, "summaries", "truncated")?, "summaries")?,
    };
    Ok(Answer::Threads(ThreadSet::new(
        request.provider.clone(),
        review.clone(),
        threads,
        conversation,
        truncated,
    )))
}

pub(super) fn to_json(value: &ComponentDataValue) -> serde_json::Value {
    match value {
        ComponentDataValue::Null => serde_json::Value::Null,
        ComponentDataValue::Boolean(flag) => (*flag).into(),
        ComponentDataValue::Number(number) => {
            if number.fract() == 0. && number.abs() < 9e15 {
                (*number as i64).into()
            } else {
                serde_json::Number::from_f64(*number).map_or(serde_json::Value::Null, Into::into)
            }
        }
        ComponentDataValue::String(text) => text.clone().into(),
        ComponentDataValue::Array(items) => items.iter().map(to_json).collect(),
        ComponentDataValue::Object(fields) => fields
            .iter()
            .map(|(name, value)| (name.clone(), to_json(value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
    }
}

/// Whether `text` appears unchanged as a string anywhere in `value`.
fn carries(value: &serde_json::Value, text: &str) -> bool {
    match value {
        serde_json::Value::String(found) => found == text,
        serde_json::Value::Array(items) => items.iter().any(|item| carries(item, text)),
        serde_json::Value::Object(fields) => fields.values().any(|item| carries(item, text)),
        _ => false,
    }
}

/// Reads a provider's description of one write and refuses what the host will
/// not send: another method, a path that leaves the provider's API, a body that
/// is not an object, or one that does not carry the reviewer's own text.
pub(crate) fn translate_prepared(
    value: &ComponentDataValue,
    request: &ForgeRequest,
) -> Result<Answer, String> {
    let at = "the prepared request";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "write"], at)?;
    echo(fields, request, at)?;
    let write = as_object(field(fields, "write", at)?, "write")?;
    only(
        write,
        &["method", "path", "body", "accept", "destination", "account"],
        "write",
    )?;
    let method = as_string(field(write, "method", "write")?, "method")?;
    if method != "POST" {
        return Err(format!(
            "the host sends only the POST of a reply; the provider asked for {method}"
        ));
    }
    let path = as_string(field(write, "path", "write")?, "path")?.to_owned();
    exchange::validate_path(&path).map_err(|problem| format!("write path: {problem}"))?;
    if path.contains('?') {
        return Err("write path: a write has no query".to_owned());
    }
    let body = match field(write, "body", "write")? {
        ComponentDataValue::Object(_) => to_json(field(write, "body", "write")?),
        other => {
            return Err(format!(
                "write body must be an object, got {}",
                describe(other)
            ));
        }
    };
    let encoded = serde_json::to_string(&body).map_err(|error| error.to_string())?;
    let bound = match &request.operation {
        ForgeOperation::Submit { .. } => super::submission::MAX_SUBMISSION_WRITE_BYTES,
        _ => MAX_WRITE_BODY,
    };
    if encoded.len() > bound {
        return Err(format!("write body is larger than {bound} bytes"));
    }
    if let ForgeOperation::Reply { text, .. } = &request.operation
        && !carries(&body, text)
    {
        return Err("the prepared request does not carry the reviewer's text unchanged".to_owned());
    }
    // A submission is read back from the request itself: the host knows what the
    // reviewer selected, and refuses a request that carries more, less or
    // something changed.
    let review = match &request.operation {
        ForgeOperation::Submit { submission, .. } => Some(
            super::submission::ReviewWrite::read(&body, submission)
                .map_err(|problem| format!("the prepared review was refused: {problem}"))?,
        ),
        _ => None,
    };
    let accept = match optional(write, "accept") {
        None => None,
        Some(value) => {
            let accept = as_string(value, "write accept")?;
            // The same plain media-type rule a fetch applies.
            exchange::parse_requests(&ComponentDataValue::Array(vec![
                ComponentDataValue::Object(vec![
                    ("id".to_owned(), ComponentDataValue::String("a".to_owned())),
                    (
                        "path".to_owned(),
                        ComponentDataValue::String("/x".to_owned()),
                    ),
                    (
                        "accept".to_owned(),
                        ComponentDataValue::String(accept.to_owned()),
                    ),
                ]),
            ]))
            .map_err(|_| "write accept is not a plain media type".to_owned())?;
            Some(accept.to_owned())
        }
    };
    let destination = short_text(write, "destination", "write", MAX_DESTINATION)?;
    let account = match optional(write, "account") {
        None => None,
        Some(_) => Some(short_text(write, "account", "write", MAX_AUTHOR)?),
    };
    Ok(Answer::Prepared(PreparedWrite {
        review,
        path,
        body,
        accept,
        destination,
        account,
    }))
}

/// Reads the description of the comment a forge created.
pub(crate) fn translate_comment(
    value: &ComponentDataValue,
    request: &ForgeRequest,
) -> Result<Answer, String> {
    let at = "the created comment";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "comment"], at)?;
    echo(fields, request, at)?;
    let comment = as_object(field(fields, "comment", at)?, "comment")?;
    only(
        comment,
        &["id", "author", "created_at", "body", "url"],
        "comment",
    )?;
    Ok(Answer::Comment(comment_from(comment, "comment")?))
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// Why the host refuses to start a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyRefusal {
    /// A reply is posted as an account, and none is connected.
    AccountRequired,
    /// The provider does not reply, or there is nothing to reply in.
    Unavailable(String),
}

impl ForgeState {
    /// Drops the discussion, and any reply, of the review that was on screen.
    pub(super) fn forget_discussion(&mut self) {
        self.touch();
        self.threads = None;
        self.threads_job = None;
        self.write = None;
        self.write_job = None;
        self.forget_submission();
        self.forget_revisions();
        self.forget_file_reads();
        self.forget_commits();
    }

    /// A number that changes whenever the discussion or the reply does, so a
    /// reader can tell cheaply that it must look again.
    pub(crate) fn discussion_revision(&self) -> u64 {
        self.discussion_revision
    }

    pub(super) fn touch(&mut self) {
        self.discussion_revision = self.discussion_revision.wrapping_add(1);
    }

    /// The discussion of the opened review, when it is one a provider reads.
    pub(crate) fn threads(&self) -> Option<&ForgeThreads> {
        self.threads.as_ref()
    }

    /// Where the current reply stands.
    pub(crate) fn write(&self) -> Option<&ForgeWrite> {
        self.write.as_ref()
    }

    pub(super) fn opened_url(&self) -> Option<(String, String)> {
        match self.last_open.as_ref()? {
            (provider, ForgeOperation::Open { url, .. }) => Some((provider.clone(), url.clone())),
            _ => None,
        }
    }

    /// Starts reading the discussion of the review that was just opened.
    pub(super) fn begin_threads_after_open(&mut self) {
        let Some((provider, _)) = self.opened_url() else {
            return;
        };
        let opening = self
            .request
            .as_ref()
            .is_some_and(|request| matches!(request.operation, ForgeOperation::Open { .. }));
        if !opening || self.reviews.is_none() {
            return;
        }
        if !self
            .provider(&provider)
            .is_some_and(|entry| entry.supports(ForgeCapability::Threads))
        {
            self.threads = Some(ForgeThreads::Unsupported);
            self.touch();
            return;
        }
        self.request_threads();
    }

    /// Reads the discussion of the opened review again.
    ///
    /// Whatever an earlier read is still doing is abandoned: its answer would
    /// belong to a generation nothing is waiting for.
    pub(crate) fn request_threads(&mut self) -> bool {
        self.touch();
        let Some((provider, url)) = self.opened_url() else {
            return false;
        };
        let Some(review) = self
            .reviews
            .as_ref()
            .and_then(|set| set.reviews().first())
            .map(|review| review.metadata().id().clone())
        else {
            return false;
        };
        let Some(declared) = self.provider(&provider) else {
            return false;
        };
        if !declared.supports(ForgeCapability::Threads) {
            self.threads = Some(ForgeThreads::Unsupported);
            return false;
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.threads = Some(ForgeThreads::Loading);
        self.threads_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Threads { url, review },
            },
            Vec::new(),
        ));
        true
    }

    /// Starts preparing a reply with `text` to the thread `thread`, whose first
    /// comment is `root`.
    pub(crate) fn prepare_reply(
        &mut self,
        thread: &ThreadId,
        root: &str,
        text: &str,
    ) -> Result<(), ReplyRefusal> {
        let Some((provider, url)) = self.opened_url() else {
            return Err(ReplyRefusal::Unavailable(
                "There is no opened pull request to reply in.".to_owned(),
            ));
        };
        let Some(declared) = self.provider(&provider) else {
            return Err(ReplyRefusal::Unavailable(
                "The provider is not loaded.".to_owned(),
            ));
        };
        if !declared.supports(ForgeCapability::Reply) {
            return Err(ReplyRefusal::Unavailable(format!(
                "{} does not take replies from Proofread.",
                declared.title
            )));
        }
        if !self.account_connected(&provider) {
            return Err(ReplyRefusal::AccountRequired);
        }
        if matches!(
            self.write,
            Some(ForgeWrite::Sending { .. } | ForgeWrite::Preparing { .. })
        ) {
            return Err(ReplyRefusal::Unavailable(
                "A reply is already being sent.".to_owned(),
            ));
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.touch();
        self.generation = self.generation.wrapping_add(1).max(1);
        self.write = Some(ForgeWrite::Preparing {
            thread: thread.clone(),
        });
        self.write_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Reply {
                    url,
                    root: root.to_owned(),
                    text: text.to_owned(),
                },
            },
            Vec::new(),
        ));
        Ok(())
    }

    /// Lets go of the reply: nothing was sent, and nothing will be.
    pub(crate) fn cancel_write(&mut self) {
        self.touch();
        if !matches!(self.write, Some(ForgeWrite::Sending { .. })) {
            self.write = None;
            self.write_job = None;
        }
    }

    pub(super) fn slot_of(&self, generation: u64) -> Option<Slot> {
        if self
            .threads_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Threads)
        } else if self
            .write_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Write)
        } else if self
            .revisions_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Revisions)
        } else if self
            .update_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Update)
        } else if self
            .submit
            .job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Submit)
        } else if self
            .commits_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Commits)
        } else if self
            .waiting_job
            .as_ref()
            .is_some_and(|job| job.request.generation == generation)
        {
            Some(Slot::Waiting)
        } else {
            None
        }
    }

    fn job(&self, slot: Slot) -> Option<&Job> {
        match slot {
            Slot::Threads => self.threads_job.as_ref(),
            Slot::Write => self.write_job.as_ref(),
            Slot::Revisions => self.revisions_job.as_ref(),
            Slot::Update => self.update_job.as_ref(),
            Slot::Submit => self.submit.job.as_ref(),
            Slot::Commits => self.commits_job.as_ref(),
            Slot::Waiting => self.waiting_job.as_ref(),
        }
    }

    fn job_mut(&mut self, slot: Slot) -> Option<&mut Job> {
        match slot {
            Slot::Threads => self.threads_job.as_mut(),
            Slot::Write => self.write_job.as_mut(),
            Slot::Revisions => self.revisions_job.as_mut(),
            Slot::Update => self.update_job.as_mut(),
            Slot::Submit => self.submit.job.as_mut(),
            Slot::Commits => self.commits_job.as_mut(),
            Slot::Waiting => self.waiting_job.as_mut(),
        }
    }

    pub(crate) fn is_side_generation(&self, generation: u64) -> bool {
        self.slot_of(generation).is_some()
    }

    /// What the host fetched for the request of `generation` so far.
    pub(crate) fn responses_of(&self, generation: u64) -> &[ProviderResponse] {
        match self.slot_of(generation) {
            Some(slot) => self.job(slot).map_or(&[], |job| job.responses.as_slice()),
            None => &self.responses,
        }
    }

    /// The secondary requests this provider's surface must answer now.
    pub(crate) fn side_requests(&self, provider: &str, token: u64) -> Vec<ForgeRequest> {
        if self
            .provider(provider)
            .is_none_or(|entry| entry.session != token)
        {
            return Vec::new();
        }
        [
            Slot::Threads,
            Slot::Write,
            Slot::Revisions,
            Slot::Update,
            Slot::Submit,
            Slot::Commits,
            Slot::Waiting,
        ]
        .into_iter()
        .filter_map(|slot| self.job(slot))
        .filter(|job| !job.fetching && !job.answered && job.request.provider == provider)
        .map(|job| job.request.clone())
        .collect()
    }

    /// Accepts a provider's request for host-made requests on a secondary
    /// request.
    pub(crate) fn begin_side_fetch(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        requests: Vec<ProviderRequest>,
    ) -> Option<FetchJob> {
        let slot = self.slot_of(generation)?;
        let declared = self.provider(provider)?;
        if declared.session != token {
            return None;
        }
        let title = declared.title.clone();
        let base = self.api_base(provider);
        let job = self.job(slot)?;
        if job.request.provider != provider || job.fetching {
            return None;
        }
        let problem = if job.round >= exchange::MAX_ROUNDS {
            Some(format!(
                "{title} did not finish after {} rounds of requests.",
                exchange::MAX_ROUNDS
            ))
        } else if requests
            .iter()
            .any(|request| job.responses.iter().any(|seen| seen.id == request.id))
        {
            Some("The provider repeated a request id from an earlier round.".to_owned())
        } else if base.is_none() {
            Some(format!(
                "{title} declared no API address for the host to use."
            ))
        } else {
            None
        };
        if let Some(problem) = problem {
            self.fail_side(
                generation,
                ForgeFailure::new(ForgeFailureKind::Other, problem),
            );
            return None;
        }
        let token = self
            .accounts
            .as_ref()
            .and_then(|accounts| accounts.token(provider));
        self.job_mut(slot)?.fetching = true;
        Some(FetchJob {
            generation,
            base: base?,
            token,
            requests,
        })
    }

    /// Takes the outcome of a secondary request's fetch.
    pub(super) fn finish_side_fetch(
        &mut self,
        generation: u64,
        outcome: Result<Vec<ProviderResponse>, exchange::Unreachable>,
    ) -> bool {
        let Some(slot) = self.slot_of(generation) else {
            return false;
        };
        match outcome {
            Ok(responses) => {
                let Some(job) = self.job_mut(slot) else {
                    return false;
                };
                if !job.fetching {
                    return false;
                }
                job.responses.extend(responses);
                job.round += 1;
                job.fetching = false;
            }
            Err(exchange::Unreachable(reason)) => {
                let title = self
                    .job(slot)
                    .map_or_else(|| "the service".to_owned(), |job| job.request.title.clone());
                self.fail_side(
                    generation,
                    ForgeFailure::new(
                        ForgeFailureKind::Unreachable,
                        format!("Couldn't reach {title}: {reason}."),
                    ),
                );
            }
        }
        true
    }

    /// Ends a secondary request with a failure.
    pub(crate) fn fail_side(&mut self, generation: u64, failure: ForgeFailure) -> bool {
        self.touch();
        match self.slot_of(generation) {
            Some(Slot::Threads) => {
                self.threads_job = None;
                self.threads = Some(ForgeThreads::Failed(failure));
                true
            }
            Some(Slot::Write) => {
                // Only a request that was still being prepared fails this way;
                // a reply already sent is reported by what the forge answered.
                if let Some(ForgeWrite::Preparing { thread }) = &self.write {
                    self.write = Some(ForgeWrite::PrepareFailed {
                        thread: thread.clone(),
                        failure,
                    });
                    self.write_job = None;
                } else if matches!(self.write, Some(ForgeWrite::Sending { .. })) {
                    // The reply went out; only reading back what it created
                    // failed.
                    if let Some(ForgeWrite::Sending { thread }) = self.write.take() {
                        self.write = Some(ForgeWrite::Accepted {
                            thread,
                            comment: None,
                        });
                    }
                    self.write_job = None;
                }
                true
            }
            Some(Slot::Revisions) => {
                self.revisions_job = None;
                self.revision_check = Some(RevisionCheck::Failed(failure));
                true
            }
            Some(Slot::Update) => {
                self.update_job = None;
                self.staged = None;
                self.update_state = Some(ForgeUpdate::Failed(failure));
                true
            }
            Some(Slot::Submit) => {
                self.fail_submission(failure);
                true
            }
            Some(Slot::Commits) => {
                self.commits_job = None;
                self.commits = Some(ForgeCommits::Failed(failure));
                true
            }
            Some(Slot::Waiting) => {
                self.waiting_job = None;
                if let Some(read) = self.waiting.as_mut() {
                    read.state = ForgeWaiting::Failed(failure);
                }
                true
            }
            None => false,
        }
    }

    pub(super) fn live(&self, token: u64, generation: u64, provider: &str) -> Option<Slot> {
        let slot = self.slot_of(generation)?;
        let session_ok = self
            .provider(provider)
            .is_some_and(|entry| entry.session == token);
        let provider_ok = self
            .job(slot)
            .is_some_and(|job| job.request.provider == provider);
        (session_ok && provider_ok).then_some(slot)
    }

    /// Stores the discussion a provider answered, if it still answers the
    /// current read.
    pub(crate) fn store_threads(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        set: ThreadSet,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Threads) {
            return false;
        }
        self.touch();
        if let Some(job) = self.threads_job.as_mut() {
            job.answered = true;
        }
        self.threads = Some(ForgeThreads::Loaded(set));
        true
    }

    /// Stores the request a provider prepared, ready for the reviewer.
    pub(crate) fn store_prepared(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        prepared: PreparedWrite,
    ) -> bool {
        match self.live(token, generation, provider) {
            Some(Slot::Write) => {}
            Some(Slot::Submit) => return self.store_prepared_submission(prepared),
            _ => return false,
        }
        self.touch();
        let Some(ForgeWrite::Preparing { thread }) = self.write.clone() else {
            return false;
        };
        let Some(job) = self.write_job.as_mut() else {
            return false;
        };
        let ForgeOperation::Reply { text, .. } = &job.request.operation else {
            return false;
        };
        let text = text.clone();
        job.answered = true;
        let api = self.api_base(provider).unwrap_or_default();
        self.write = Some(ForgeWrite::Confirm(PreparedReply {
            thread,
            text,
            destination: prepared.destination,
            account: prepared.account,
            method: "POST".to_owned(),
            api,
            path: prepared.path,
            body: prepared.body.to_string(),
            accept: prepared.accept,
        }));
        true
    }

    /// The reviewer confirmed: take the prepared request, once, to be sent.
    ///
    /// Only a reply that is waiting for confirmation can be taken, and taking
    /// it moves it on, so a second confirmation finds nothing to send.
    pub(crate) fn confirm_write(&mut self) -> Option<SendJob> {
        self.touch();
        let Some(ForgeWrite::Confirm(prepared)) = self.write.clone() else {
            return None;
        };
        let job = self.write_job.as_ref()?;
        let provider = job.request.provider.clone();
        let generation = job.request.generation;
        let base = self.api_base(&provider)?;
        let token = self
            .accounts
            .as_ref()
            .and_then(|accounts| accounts.token(&provider));
        self.write = Some(ForgeWrite::Sending {
            thread: prepared.thread.clone(),
        });
        self.write_job
            .as_mut()
            .expect("the job was just read")
            .answered = true;
        Some(SendJob {
            generation,
            base,
            token,
            request: exchange::WriteRequest {
                path: prepared.path,
                body: prepared.body,
                accept: prepared.accept,
            },
        })
    }

    /// Takes what the forge answered to the confirmed write.
    pub(crate) fn finish_send(
        &mut self,
        generation: u64,
        outcome: Result<exchange::WriteResponse, exchange::NoAnswer>,
    ) -> bool {
        if self.slot_of(generation) != Some(Slot::Write) {
            return false;
        }
        let Some(ForgeWrite::Sending { thread }) = self.write.clone() else {
            return false;
        };
        self.touch();
        let title = self
            .write_job
            .as_ref()
            .map_or_else(|| "the service".to_owned(), |job| job.request.title.clone());
        match outcome {
            Err(exchange::NoAnswer(reason)) => {
                self.write = Some(ForgeWrite::Unknown {
                    thread,
                    why: format!(
                        "{title} did not answer ({reason}), so it is not known whether it \
                         received the reply."
                    ),
                });
                self.write_job = None;
            }
            Ok(response) if (200..300).contains(&response.status) => {
                let Some(job) = self.write_job.take() else {
                    return false;
                };
                let ForgeOperation::Reply { url, root, .. } = job.request.operation.clone() else {
                    return false;
                };
                // Hand the answer back to the provider so it can say what was
                // created. The reply is already sent: whatever comes of this,
                // it is reported as accepted.
                self.generation = self.generation.wrapping_add(1).max(1);
                self.write_job = Some(Job::new(
                    ForgeRequest {
                        generation: self.generation,
                        operation: ForgeOperation::Written { url, root },
                        ..job.request
                    },
                    vec![ProviderResponse {
                        id: "written".to_owned(),
                        status: response.status,
                        authenticated: true,
                        body_use: BodyUse::Text,
                        body: response.body,
                        link: None,
                    }],
                ));
            }
            Ok(response) => {
                self.write = Some(ForgeWrite::NotPosted {
                    thread,
                    why: explain_rejection(&title, &response, Write::Reply),
                });
                self.write_job = None;
            }
        }
        true
    }

    /// Stores the comment the forge created, joining it to its thread.
    pub(crate) fn store_comment(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        comment: ThreadComment,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Write) {
            return false;
        }
        self.touch();
        let Some(ForgeWrite::Sending { thread }) = self.write.clone() else {
            return false;
        };
        if let Some(job) = self.write_job.as_mut() {
            job.answered = true;
        }
        if let Some(ForgeThreads::Loaded(set)) = self.threads.as_mut()
            && let Some(found) = set.thread_mut(&thread)
        {
            found.push(comment.clone());
        }
        self.write = Some(ForgeWrite::Accepted {
            thread,
            comment: Some(comment),
        });
        true
    }
}

/// What a write was, for the words that say why the forge did not take it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Write {
    Reply,
    Review,
}

/// Why the forge did not take a write, in words the reviewer acts on.
pub(super) fn explain_rejection(
    title: &str,
    response: &exchange::WriteResponse,
    write: Write,
) -> String {
    let said = response
        .body
        .as_deref()
        .and_then(|body| serde_json::from_slice::<serde_json::Value>(body).ok())
        .and_then(|value| value["message"].as_str().map(str::to_owned))
        .map(|message| {
            message
                .chars()
                .filter(|ch| !ch.is_control())
                .take(200)
                .collect::<String>()
        })
        .filter(|message| !message.is_empty());
    let reason = match response.status {
        401 => {
            format!("{title} did not accept the connected account (HTTP 401). Connect it again.")
        }
        403 if write == Write::Review => format!(
            "{title} does not allow the connected account to submit a review here (HTTP 403)."
        ),
        403 => format!("{title} does not allow the connected account to reply here (HTTP 403)."),
        404 if write == Write::Review => format!(
            "{title} says the pull request no longer exists, or the account cannot see it \
             (HTTP 404)."
        ),
        404 => format!(
            "{title} says the thread or the pull request no longer exists, or the account \
             cannot see it (HTTP 404)."
        ),
        422 if write == Write::Review => {
            format!("{title} did not accept this review (HTTP 422). Nothing was published.")
        }
        422 => format!("{title} did not accept this reply (HTTP 422)."),
        status => format!("{title} answered with an error (HTTP {status})."),
    };
    match said {
        Some(said) => {
            // What the forge said is its own words: end them with a stop so the
            // sentence that follows does not run on from them.
            let said = said.trim_end();
            let stop = if said.ends_with(['.', '!', '?']) {
                ""
            } else {
                "."
            };
            format!("{reason} It said: {said}{stop}")
        }
        None => reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> ComponentDataValue {
        ComponentDataValue::String(value.to_owned())
    }

    fn object(fields: Vec<(&str, ComponentDataValue)>) -> ComponentDataValue {
        ComponentDataValue::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    /// A state with a provider that replies, an account, and an opened review.
    fn replying_state() -> (ForgeState, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-discussion-state-{}-{:?}",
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
                    operations: Some(vec![
                        ForgeCapability::Open,
                        ForgeCapability::Threads,
                        ForgeCapability::Reply,
                    ]),
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.github.com".to_owned()),
                    ..ProviderOptions::default()
                },
            )
            .expect("declared");
        state.finish_load("dev.proofread.github");
        state
            .request_open("https://github.com/octo/proofread/pull/12")
            .expect("opens");
        (state, token)
    }

    fn reply_request(text: &str) -> ForgeRequest {
        ForgeRequest {
            generation: 7,
            plugin: "dev.proofread.github".to_owned(),
            provider: "github".to_owned(),
            title: "GitHub".to_owned(),
            operation: ForgeOperation::Reply {
                url: "https://github.com/octo/proofread/pull/12".to_owned(),
                root: "1001".to_owned(),
                text: text.to_owned(),
            },
        }
    }

    fn prepared(method: &str, path: &str, body: ComponentDataValue) -> ComponentDataValue {
        object(vec![
            ("schema", string(WRITE_SCHEMA)),
            ("request", ComponentDataValue::Number(7.)),
            ("provider", string("github")),
            (
                "write",
                object(vec![
                    ("method", string(method)),
                    ("path", string(path)),
                    ("body", body),
                    ("destination", string("Reply in thread 1001")),
                ]),
            ),
        ])
    }

    const REPLY_PATH: &str = "/repos/octo/proofread/pulls/12/comments/1001/replies";

    #[test]
    fn a_prepared_reply_is_only_the_one_post_carrying_the_reviewers_text() {
        let request = reply_request("Thanks!");
        let body = || object(vec![("body", string("Thanks!"))]);
        match translate_prepared(&prepared("POST", REPLY_PATH, body()), &request) {
            Ok(Answer::Prepared(write)) => {
                assert_eq!(write.path, REPLY_PATH);
                assert_eq!(write.body, serde_json::json!({"body": "Thanks!"}));
            }
            other => panic!("{other:?}"),
        }
        for (method, path, why) in [
            ("DELETE", REPLY_PATH, "another method"),
            ("PUT", REPLY_PATH, "another method"),
            ("GET", REPLY_PATH, "a read is not a write"),
            ("POST", "https://evil.example/x", "another host"),
            ("POST", "//evil.example/x", "another host"),
            ("POST", "/repos/../admin", "outside the API"),
            (
                "POST",
                "/repos/o/r/pulls/1/comments/1/replies?x=1",
                "a query",
            ),
            ("POST", "repos/no-slash", "not origin-relative"),
        ] {
            assert!(
                translate_prepared(&prepared(method, path, body()), &request).is_err(),
                "{why}: {method} {path}"
            );
        }
        // A provider cannot show one text and send another.
        let other = object(vec![("body", string("Something else"))]);
        assert!(
            translate_prepared(&prepared("POST", REPLY_PATH, other), &request)
                .unwrap_err()
                .contains("reviewer's text")
        );
        assert!(
            translate_prepared(&prepared("POST", REPLY_PATH, string("Thanks!")), &request).is_err(),
            "a body is an object"
        );
    }

    #[test]
    fn a_provider_cannot_make_the_host_send_anything_by_itself() {
        let (mut state, token) = replying_state();
        // Nothing prepared: nothing to send.
        assert!(state.confirm_write().is_none());

        let thread = ThreadId::new("github", "1001");
        state.prepare_reply(&thread, "1001", "Thanks!").unwrap_err();
        // Posting needs an account.
        state.connect_account("github", "ghp_token").unwrap();
        state.prepare_reply(&thread, "1001", "Thanks!").unwrap();
        assert!(
            state.confirm_write().is_none(),
            "preparing is not confirming"
        );
        let request = state.side_requests("github", token).remove(0);
        assert!(state.store_prepared(
            token,
            request.generation,
            "github",
            PreparedWrite {
                review: None,
                path: REPLY_PATH.to_owned(),
                body: serde_json::json!({"body": "Thanks!"}),
                accept: None,
                destination: "Reply in thread 1001".to_owned(),
                account: Some("grace".to_owned()),
            }
        ));
        assert!(matches!(state.write(), Some(ForgeWrite::Confirm(_))));
        // Only a confirmation moves it on, and only once.
        let job = state.confirm_write().expect("the confirmed reply");
        assert_eq!(job.request.path, REPLY_PATH);
        assert_eq!(job.base, "https://api.github.com");
        assert!(
            state.confirm_write().is_none(),
            "a second confirmation sends nothing"
        );
        // A stale session cannot answer for it.
        assert!(state.side_requests("github", token + 1).is_empty());
    }

    #[test]
    fn what_the_forge_answered_decides_what_the_thread_says() {
        let (mut state, token) = replying_state();
        let thread = ThreadId::new("github", "1001");
        let confirm = |state: &mut ForgeState| {
            state.connect_account("github", "ghp_token").unwrap();
            state.prepare_reply(&thread, "1001", "Thanks!").unwrap();
            let request = state.side_requests("github", token).remove(0);
            state.store_prepared(
                token,
                request.generation,
                "github",
                PreparedWrite {
                    review: None,
                    path: REPLY_PATH.to_owned(),
                    body: serde_json::json!({"body": "Thanks!"}),
                    accept: None,
                    destination: "d".to_owned(),
                    account: None,
                },
            );
            state.confirm_write().expect("confirmed").generation
        };
        let said = |status: u16, body: &str| exchange::WriteResponse {
            status,
            body: Some(body.as_bytes().to_vec()),
        };

        let generation = confirm(&mut state);
        assert!(state.finish_send(
            generation,
            Ok(said(403, r#"{"message":"Forbidden thing"}"#))
        ));
        let Some(ForgeWrite::NotPosted { why, .. }) = state.write().cloned() else {
            panic!("{:?}", state.write());
        };
        assert!(
            why.contains("does not allow") && why.contains("Forbidden thing"),
            "{why}"
        );
        state.cancel_write();

        let generation = confirm(&mut state);
        assert!(state.finish_send(generation, Err(exchange::NoAnswer("timed out".into()))));
        let Some(ForgeWrite::Unknown { why, .. }) = state.write().cloned() else {
            panic!("{:?}", state.write());
        };
        assert!(why.contains("not known whether"), "{why}");
        state.cancel_write();

        // A late answer for a confirmation made in a review that is no longer
        // the one on screen is ignored.
        let old = confirm(&mut state);
        state
            .request_open("https://github.com/octo/proofread/pull/13")
            .unwrap();
        assert!(
            !state.finish_send(old, Ok(said(201, "{}"))),
            "an answer nobody waits for changes nothing"
        );
        assert!(state.write().is_none());
    }
}
