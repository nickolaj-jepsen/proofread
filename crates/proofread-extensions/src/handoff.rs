//! The host/plugin handoff-format boundary: the request a formatter turns into
//! one document, the document it answers with, and who owns either.
//!
//! A handoff format is its own contribution family. A plugin declares one or
//! more formats through [`HANDOFF_HOST_FUNCTION`] and answers requests through
//! a native [`HANDOFF_COMPONENT`] host element, exactly as a grouping provider
//! answers through its own element; the families never share a contribution, a
//! request or a result.
//!
//! # The request: `proofread.handoff-request/1`
//!
//! The host calls the formatter's function with `(request, contract, document)`:
//! the request's generation, the contract version, and one JSON text. It is
//! built from the reviewer's *selected* findings and nothing else of the draft:
//!
//! ```text
//! { "schema": "proofread.handoff-request/1", "request": <generation>,
//!   "repository": { "kind": "pull-request", "forge": "GitHub",
//!                   "repository": "owner/repo", "number": 12 | null,
//!                   "title": "...", "url": "..." | null }
//!                 | { "kind": "local", "name": "...",
//!                     "remotes": [ { "name": "origin", "url": "..." } ] },
//!   "revisions": { "comparison": "merge-base-to-head" | "tip-to-tip",
//!                  "base": { "name": "...", "id": "<full id>" },
//!                  "head": { "name": "...", "id": "<full id>" },
//!                  "merge_base": "<full id>" | null,
//!                  "since": "<full id>" | null },
//!   "outcome": "what the reviewer asked for; empty when nothing was asked",
//!   "findings": [ { "text": "exactly as written",
//!                   "scope": "comparison" | "file" | "line",
//!                   "path": "...", "old_path": "..." | null,
//!                   "side": "original" | "modified", "line": 42,
//!                   "snippet": { "first_line": 40, "focus": 2,
//!                                "lines": ["...", "...", "..."] },
//!                   "standing": "as-written" | "moved" | "unmatched",
//!                   "moved_from": 40, "reason": "...",
//!                   "written_against": { "base": "<id>", "head": "<id>" } } ] }
//! ```
//!
//! `path`, `old_path`, `side`, `line` and `snippet` are present for the scopes
//! that have them. `written_against` is present only when the finding was
//! written against other revisions than `revisions`. The request carries no
//! unselected finding, no forge selection or summary, no coverage, no
//! publication history, no token and no local path. A formatter has no network,
//! forge or account access through this contract.
//!
//! # The answer: `proofread.handoff-document/1`
//!
//! The formatter returns one object, and only these fields:
//! `{ schema, request, media_type, file_name, text }`.
//!
//! The host refuses the answer, and shows why instead of a document, when:
//!
//! - `schema` is not `proofread.handoff-document/1`, a field is missing, or an
//!   unknown field is present;
//! - `request` is not the generation of the current request (a late answer for
//!   an older request is stale and is dropped without a message);
//! - `media_type` is not the one the format declared (it must be `text/...`);
//! - `file_name` is empty, longer than [`MAX_FILE_NAME_CHARS`], has a path
//!   separator or one of `: * ? " < > |`, a control character, a leading `.` or
//!   a leading or trailing space or dot, or is a reserved device name;
//! - `text` is empty, is longer than [`MAX_DOCUMENT_BYTES`] (512 KiB) of UTF-8,
//!   or holds a control character other than newline and tab.
//!
//! # Ownership and staleness
//!
//! A format belongs to one plugin load (the session token the host issued).
//! Several plugins may each declare formats; two with the same format id are
//! refused, naming both. Unloading a plugin removes its formats and any request
//! or document that was for one of them, and leaves the draft and the selection
//! untouched. An answer is stored only if it echoes the current generation and
//! comes from the load that owns the format.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_shell::{ComponentDataValue, HostArguments, HostError, HostResult, HostValue};
use proofread_comparison::Side;
use proofread_review::{
    HANDOFF_CONTRACT_VERSION, HandoffFinding, HandoffPlace, HandoffRepository, HandoffRequest,
    HandoffStanding,
};
use serde_json::{Value, json};

use crate::bridge::BridgeState;

/// The `HostModule` function a plugin calls to declare a handoff format.
pub const HANDOFF_HOST_FUNCTION: &str = "register_handoff_format";

/// The native component a plugin constructs with its formatting function.
pub const HANDOFF_COMPONENT: &str = "HandoffFormatter";

/// The schema string a handoff request carries.
pub const HANDOFF_REQUEST_SCHEMA: &str = "proofread.handoff-request/1";

/// The schema string a handoff document must carry.
pub const HANDOFF_DOCUMENT_SCHEMA: &str = "proofread.handoff-document/1";

/// The most bytes of UTF-8 a document's text may hold.
pub const MAX_DOCUMENT_BYTES: usize = 512 * 1024;

/// The most characters a suggested file name may hold.
pub const MAX_FILE_NAME_CHARS: usize = 100;

/// The longest format identity.
const MAX_FORMAT_ID: usize = 64;

/// The longest format title.
const MAX_FORMAT_TITLE: usize = 64;

/// The longest declared media type.
const MAX_MEDIA_TYPE: usize = 100;

/// One handoff format a plugin declared while loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffFormat {
    id: String,
    title: String,
    media_type: String,
    plugin: String,
}

impl HandoffFormat {
    /// The format's stable identity.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name the reviewer reads, such as `Markdown`.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The media type of the documents it produces.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// The plugin that provides it, so the format's source can be inspected.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }
}

/// The one document a formatter answered with, once validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffDocument {
    media_type: String,
    file_name: String,
    text: String,
}

impl HandoffDocument {
    /// The media type, as the format declared it.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// The file name the formatter suggests, safe to offer a save prompt.
    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    /// The exact text that is previewed, copied and saved.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// What the handoff family holds for the request that was last made.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HandoffState {
    /// No loaded plugin contributes a handoff format.
    Unavailable,
    /// Formats exist but no request was made.
    Idle,
    /// The request was made and the formatter has not answered.
    Preparing {
        /// The format asked.
        format: String,
        /// What it was asked for.
        request: Box<HandoffRequest>,
    },
    /// The formatter answered and the host accepted the document.
    Ready {
        /// The format that answered.
        format: String,
        /// What it was asked for: compare it with what the review needs now.
        request: Box<HandoffRequest>,
        /// The document, exactly.
        document: HandoffDocument,
    },
    /// The formatter failed or its answer was refused.
    Failed {
        /// The format asked.
        format: Option<String>,
        /// What it was asked for, when a request was made.
        request: Option<Box<HandoffRequest>>,
        /// Why, in words.
        message: String,
    },
}

/// The request currently asked of a formatter.
#[derive(Clone, Debug)]
pub(crate) struct HandoffAsk {
    generation: u64,
    format: String,
    request: HandoffRequest,
}

impl HandoffAsk {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn format(&self) -> &str {
        &self.format
    }

    /// The request as the one JSON text the formatter receives.
    pub(crate) fn json(&self) -> String {
        request_json(self.generation, &self.request).to_string()
    }
}

struct OwnedFormat {
    format: HandoffFormat,
    session: u64,
}

/// Everything the handoff family owns.
#[derive(Default)]
pub(crate) struct HandoffFamily {
    formats: Vec<OwnedFormat>,
    generation: u64,
    ask: Option<HandoffAsk>,
    document: Option<HandoffDocument>,
    error: Option<String>,
}

impl HandoffFamily {
    /// Declares a format for the plugin currently loading.
    pub(crate) fn register(
        &mut self,
        plugin: &str,
        session: u64,
        id: &str,
        title: &str,
        media_type: &str,
    ) -> Result<u64, String> {
        let id = id.trim();
        if id.is_empty()
            || id.len() > MAX_FORMAT_ID
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
            || !id
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        {
            return Err(format!(
                "a handoff format id must be at most {MAX_FORMAT_ID} lowercase letters, digits, \
                 `.`, `-` or `_`, and start with a letter or digit; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_FORMAT_TITLE {
            return Err(format!(
                "a handoff format needs a title of at most {MAX_FORMAT_TITLE} characters"
            ));
        }
        let media_type = media_type.trim();
        if media_type.len() > MAX_MEDIA_TYPE
            || !media_type.starts_with("text/")
            || media_type.len() == "text/".len()
            || !media_type
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "/.+-".contains(ch))
        {
            return Err(format!(
                "a handoff format's media type must be text/ followed by lowercase letters, \
                 digits, `.`, `+` or `-`; got {media_type:?}"
            ));
        }
        if let Some(held) = self.formats.iter().find(|held| held.format.id == id) {
            return Err(format!(
                "the handoff format `{id}` is already provided by `{}`; unload it before loading \
                 `{plugin}`",
                held.format.plugin
            ));
        }
        self.formats.push(OwnedFormat {
            format: HandoffFormat {
                id: id.to_owned(),
                title: title.to_owned(),
                media_type: media_type.to_owned(),
                plugin: plugin.to_owned(),
            },
            session,
        });
        Ok(session)
    }

    /// Removes every format `plugin` provided, and the request or document that
    /// was for one of them.
    pub(crate) fn unload(&mut self, plugin: &str) {
        self.formats.retain(|held| held.format.plugin != plugin);
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| !self.formats.iter().any(|held| held.format.id == ask.format))
        {
            self.forget();
        }
    }

    pub(crate) fn formats(&self) -> Vec<HandoffFormat> {
        self.formats
            .iter()
            .map(|held| held.format.clone())
            .collect()
    }

    pub(crate) fn format(&self, id: &str) -> Option<&HandoffFormat> {
        self.formats
            .iter()
            .map(|held| &held.format)
            .find(|format| format.id == id)
    }

    /// The load session that owns the format, or zero.
    pub(crate) fn session_of(&self, id: &str) -> u64 {
        self.formats
            .iter()
            .find(|held| held.format.id == id)
            .map_or(0, |held| held.session)
    }

    /// Asks `format` for a document. Returns whether anything changed: asking
    /// again for what is already asked, answered or failed changes nothing, so
    /// a failing formatter is not called in a loop; the request is forgotten
    /// (and so asked afresh) when the reviewer opens the handoff again.
    pub(crate) fn ask(&mut self, format: &str, request: HandoffRequest) -> Result<bool, String> {
        if self.format(format).is_none() {
            return Err(format!("there is no handoff format `{format}`"));
        }
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| ask.format == format && ask.request == request)
        {
            return Ok(false);
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.ask = Some(HandoffAsk {
            generation: self.generation,
            format: format.to_owned(),
            request,
        });
        self.document = None;
        self.error = None;
        Ok(true)
    }

    /// Forgets the request, its document and any failure. Returns whether
    /// there was anything to forget.
    pub(crate) fn forget(&mut self) -> bool {
        let held = self.ask.is_some() || self.document.is_some() || self.error.is_some();
        self.generation = self.generation.wrapping_add(1).max(1);
        self.ask = None;
        self.document = None;
        self.error = None;
        held
    }

    pub(crate) fn current(&self) -> Option<&HandoffAsk> {
        self.ask.as_ref()
    }

    /// Whether the current request already has its answer or its failure.
    pub(crate) fn is_settled(&self) -> bool {
        self.document.is_some() || self.error.is_some()
    }

    /// Stores a validated document if it answers the current request and
    /// comes from the load that owns the format.
    pub(crate) fn store(&mut self, token: u64, generation: u64, document: HandoffDocument) -> bool {
        let Some(ask) = self.ask.as_ref() else {
            return false;
        };
        if ask.generation != generation || self.session_of(&ask.format) != token || token == 0 {
            return false;
        }
        self.document = Some(document);
        self.error = None;
        true
    }

    /// Records why the current request has no document. A late failure for a
    /// request that is no longer current is dropped.
    pub(crate) fn fail(&mut self, token: u64, generation: u64, message: String) -> bool {
        let Some(ask) = self.ask.as_ref() else {
            return false;
        };
        if ask.generation != generation || self.session_of(&ask.format) != token || token == 0 {
            return false;
        }
        self.document = None;
        self.error = Some(message);
        true
    }

    pub(crate) fn state(&self) -> HandoffState {
        if self.formats.is_empty() {
            return HandoffState::Unavailable;
        }
        let Some(ask) = self.ask.as_ref() else {
            return HandoffState::Idle;
        };
        let format = ask.format.clone();
        let request = Box::new(ask.request.clone());
        if let Some(message) = self.error.as_ref() {
            return HandoffState::Failed {
                format: Some(format),
                request: Some(request),
                message: message.clone(),
            };
        }
        match self.document.as_ref() {
            Some(document) => HandoffState::Ready {
                format,
                request,
                document: document.clone(),
            },
            None => HandoffState::Preparing { format, request },
        }
    }
}

fn request_json(generation: u64, request: &HandoffRequest) -> Value {
    // `since` is the handoff's own: the other contracts that state revisions
    // have no scope.
    let mut revisions = revisions_json(request.revisions());
    revisions["since"] = json!(request.revisions().since);
    json!({
        "schema": HANDOFF_REQUEST_SCHEMA,
        "request": generation,
        "repository": repository_json(request.repository()),
        "revisions": revisions,
        "outcome": request.outcome(),
        "findings": request.findings().iter().map(finding_json).collect::<Vec<_>>(),
    })
}

/// The repository as every contract that describes a review states it.
pub(crate) fn repository_json(repository: &HandoffRepository) -> Value {
    match repository {
        HandoffRepository::PullRequest {
            forge,
            repository,
            number,
            title,
            url,
        } => json!({
            "kind": "pull-request",
            "forge": forge,
            "repository": repository,
            "number": number,
            "title": title,
            "url": url,
        }),
        HandoffRepository::Local { name, remotes } => json!({
            "kind": "local",
            "name": name,
            "remotes": remotes
                .iter()
                .map(|remote| json!({ "name": remote.name, "url": remote.url }))
                .collect::<Vec<_>>(),
        }),
    }
}

/// The pinned revisions as every contract that describes a review states them.
pub(crate) fn revisions_json(revisions: &proofread_review::HandoffRevisions) -> Value {
    json!({
        "comparison": revisions.comparison.token(),
        "base": { "name": revisions.base.name(), "id": revisions.base.id() },
        "head": { "name": revisions.head.name(), "id": revisions.head.id() },
        "merge_base": revisions.merge_base,
    })
}

pub(crate) fn finding_json(finding: &HandoffFinding) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("text".to_owned(), json!(finding.text));
    match &finding.place {
        HandoffPlace::Comparison => {
            object.insert("scope".to_owned(), json!("comparison"));
        }
        HandoffPlace::File { path, old_path } => {
            object.insert("scope".to_owned(), json!("file"));
            object.insert("path".to_owned(), json!(path));
            object.insert("old_path".to_owned(), json!(old_path));
        }
        HandoffPlace::Line {
            path,
            old_path,
            side,
            line,
            snippet,
        } => {
            object.insert("scope".to_owned(), json!("line"));
            object.insert("path".to_owned(), json!(path));
            object.insert("old_path".to_owned(), json!(old_path));
            object.insert(
                "side".to_owned(),
                json!(match side {
                    Side::Original => "original",
                    Side::Modified => "modified",
                }),
            );
            object.insert("line".to_owned(), json!(line));
            object.insert(
                "snippet".to_owned(),
                json!({
                    "first_line": snippet.first_line,
                    "focus": snippet.focus,
                    "lines": snippet.lines,
                }),
            );
        }
    }
    match &finding.standing {
        HandoffStanding::AsWritten => {
            object.insert("standing".to_owned(), json!("as-written"));
        }
        HandoffStanding::Moved { from } => {
            object.insert("standing".to_owned(), json!("moved"));
            object.insert("moved_from".to_owned(), json!(from));
        }
        HandoffStanding::Unmatched { reason } => {
            object.insert("standing".to_owned(), json!("unmatched"));
            object.insert("reason".to_owned(), json!(reason));
        }
    }
    if let Some((base, head)) = &finding.written_against {
        object.insert(
            "written_against".to_owned(),
            json!({ "base": base, "head": head }),
        );
    }
    Value::Object(object)
}

/// Why a formatter's answer was refused, or that it was stale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The answer is for an older request: dropped without a message.
    Stale,
    /// The answer breaks the contract.
    Refused(String),
}

/// Validates one formatter answer against the request it should answer.
pub(crate) fn validate_document(
    value: &ComponentDataValue,
    ask: &HandoffAsk,
    format: &HandoffFormat,
) -> Result<HandoffDocument, Refusal> {
    let refused = |message: String| Refusal::Refused(message);
    let ComponentDataValue::Object(fields) = value else {
        return Err(refused(format!(
            "the handoff document must be an object, got {}",
            describe(value)
        )));
    };
    for (name, _) in fields {
        if !["schema", "request", "media_type", "file_name", "text"].contains(&name.as_str()) {
            return Err(refused(format!(
                "the handoff document has unknown field `{name}`"
            )));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| refused(format!("the handoff document is missing `{name}`")))
    };
    let string = |name: &str| match field(name)? {
        ComponentDataValue::String(text) => Ok(text.clone()),
        other => Err(refused(format!(
            "`{name}` must be a string, got {}",
            describe(other)
        ))),
    };
    let schema = string("schema")?;
    if schema != HANDOFF_DOCUMENT_SCHEMA {
        return Err(refused(format!(
            "the handoff document schema is `{schema}`, expected `{HANDOFF_DOCUMENT_SCHEMA}`"
        )));
    }
    match field("request")? {
        ComponentDataValue::Number(number)
            if number.is_finite() && number.fract() == 0. && *number >= 1. =>
        {
            if *number as u64 != ask.generation {
                return Err(Refusal::Stale);
            }
        }
        other => {
            return Err(refused(format!(
                "`request` must be a whole request generation, got {}",
                describe(other)
            )));
        }
    }
    let media_type = string("media_type")?;
    if media_type != format.media_type {
        return Err(refused(format!(
            "the handoff document is `{media_type}`, but the format `{}` declared `{}`",
            format.id, format.media_type
        )));
    }
    let file_name = string("file_name")?;
    safe_file_name(&file_name).map_err(refused)?;
    let text = string("text")?;
    if text.trim().is_empty() {
        return Err(refused("the handoff document has no text".to_owned()));
    }
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(refused(format!(
            "the handoff document is {} KiB; at most {} KiB are accepted",
            text.len().div_ceil(1024),
            MAX_DOCUMENT_BYTES / 1024
        )));
    }
    if let Some(bad) = text
        .chars()
        .find(|ch| (ch.is_control() && !matches!(ch, '\n' | '\t')) || is_noncharacter(*ch))
    {
        return Err(refused(format!(
            "the handoff document holds the unprintable character U+{:04X}",
            bad as u32
        )));
    }
    Ok(HandoffDocument {
        media_type,
        file_name,
        text,
    })
}

fn is_noncharacter(ch: char) -> bool {
    matches!(ch, '\u{FFFE}' | '\u{FFFF}')
}

/// Whether `name` is a file name that is safe to offer a save prompt: one
/// path component, printable, and not special on any supported platform.
pub fn safe_file_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > MAX_FILE_NAME_CHARS {
        return Err(format!(
            "the suggested file name must be 1..={MAX_FILE_NAME_CHARS} characters"
        ));
    }
    if name
        .chars()
        .any(|ch| ch.is_control() || is_noncharacter(ch) || "/\\:*?\"<>|".contains(ch))
    {
        return Err(format!(
            "the suggested file name {name:?} has a path separator or a character that is not \
             allowed in a file name"
        ));
    }
    if name.starts_with(['.', ' ']) || name.ends_with(['.', ' ']) {
        return Err(format!(
            "the suggested file name {name:?} starts or ends with a dot or a space"
        ));
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        return Err(format!(
            "the suggested file name {name:?} is a reserved device name"
        ));
    }
    Ok(())
}

fn describe(value: &ComponentDataValue) -> &'static str {
    match value {
        ComponentDataValue::Null => "null",
        ComponentDataValue::Boolean(_) => "a boolean",
        ComponentDataValue::Number(_) => "a number",
        ComponentDataValue::String(_) => "a string",
        ComponentDataValue::Array(_) => "an array",
        ComponentDataValue::Object(_) => "an object",
    }
}

/// The host function a plugin calls to declare a handoff format.
pub(crate) fn register_format(
    bridge: &Rc<RefCell<BridgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let media_type = arguments.string(2)?;
    let session = bridge
        .borrow_mut()
        .register_handoff_format(id, title, media_type)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

/// The contract version this boundary carries, for the component signature.
pub(crate) const CONTRACT: u32 = HANDOFF_CONTRACT_VERSION;

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::PinnedRevision;
    use proofread_review::{
        Destination, FindingTarget, HandoffComparison, HandoffRevisions, ReviewDraft, ReviewId,
        ReviewSourceId,
    };

    const BASE: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";

    fn request(words: &[&str], selected: &[usize]) -> HandoffRequest {
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        let against = proofread_review::ComparisonContext::restore(
            proofread_review::ComparisonId::new("c"),
            proofread_review::SnapshotId::new("o"),
            proofread_review::SnapshotId::new("m"),
            BASE,
            HEAD,
        );
        let ids: Vec<_> = words
            .iter()
            .map(|text| {
                draft
                    .add(*text, against.clone(), FindingTarget::Comparison)
                    .unwrap()
            })
            .collect();
        for (index, id) in ids.iter().enumerate() {
            if !selected.contains(&index) {
                draft.leave_out(Destination::Handoff, id).unwrap();
            }
        }
        draft
            .set_summary(Destination::Forge, "the github summary")
            .unwrap();
        HandoffRequest::of_draft(
            &draft,
            HandoffRepository::Local {
                name: "project".to_owned(),
                remotes: Vec::new(),
            },
            HandoffRevisions {
                comparison: HandoffComparison::TipToTip,
                base: PinnedRevision::new("main", BASE),
                head: PinnedRevision::new("feature", HEAD),
                merge_base: None,
                since: None,
            },
            BASE,
            HEAD,
        )
        .unwrap()
    }

    fn family() -> HandoffFamily {
        let mut family = HandoffFamily::default();
        family
            .register("formatter", 7, "markdown", "Markdown", "text/markdown")
            .unwrap();
        family
    }

    fn answer(
        generation: f64,
        edit: impl Fn(&str, ComponentDataValue) -> ComponentDataValue,
    ) -> ComponentDataValue {
        let field = |name: &str, value: ComponentDataValue| (name.to_owned(), edit(name, value));
        ComponentDataValue::Object(vec![
            field(
                "schema",
                ComponentDataValue::String(HANDOFF_DOCUMENT_SCHEMA.into()),
            ),
            field("request", ComponentDataValue::Number(generation)),
            field(
                "media_type",
                ComponentDataValue::String("text/markdown".into()),
            ),
            field("file_name", ComponentDataValue::String("handoff.md".into())),
            field("text", ComponentDataValue::String("# Handoff\n".into())),
        ])
    }

    fn checked(
        value: &ComponentDataValue,
        family: &HandoffFamily,
    ) -> Result<HandoffDocument, Refusal> {
        let ask = family.current().unwrap();
        validate_document(value, ask, family.format("markdown").unwrap())
    }

    #[test]
    fn the_request_json_holds_only_the_selected_findings_and_no_other_draft_data() {
        let mut family = family();
        family
            .ask(
                "markdown",
                request(&["chosen words", "not chosen words"], &[0]),
            )
            .unwrap();
        let text = family.current().unwrap().json();
        assert!(text.contains("chosen words"));
        assert!(!text.contains("not chosen"), "{text}");
        assert!(!text.contains("github summary"), "{text}");
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["schema"], HANDOFF_REQUEST_SCHEMA);
        assert_eq!(parsed["request"], family.current().unwrap().generation());
        assert_eq!(parsed["revisions"]["head"]["id"], HEAD);
        assert_eq!(parsed["findings"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["findings"][0]["scope"], "comparison");
        let mut keys: Vec<_> = parsed.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "findings",
                "outcome",
                "repository",
                "request",
                "revisions",
                "schema"
            ],
            "nothing but the contract's fields"
        );
    }

    #[test]
    fn a_document_is_accepted_only_when_it_keeps_the_contract() {
        let mut family = family();
        family.ask("markdown", request(&["a"], &[0])).unwrap();
        let generation = family.current().unwrap().generation() as f64;
        let good = answer(generation, |_, value| value);
        let document = checked(&good, &family).unwrap();
        assert_eq!(document.text(), "# Handoff\n");
        assert_eq!(document.file_name(), "handoff.md");

        let with = |name: &'static str, replacement: ComponentDataValue| {
            answer(generation, move |field, value| {
                if field == name {
                    replacement.clone()
                } else {
                    value
                }
            })
        };
        let text = |text: &str| ComponentDataValue::String(text.to_owned());
        for (bad, why) in [
            (
                with("schema", text("proofread.handoff-document/2")),
                "schema",
            ),
            (with("media_type", text("text/plain")), "declared"),
            (with("file_name", text("../escape.md")), "path separator"),
            (with("file_name", text("a\\b.md")), "path separator"),
            (with("file_name", text(".hidden")), "dot or a space"),
            (with("file_name", text("CON.md")), "reserved"),
            (with("file_name", text("")), "1..="),
            (
                with("file_name", text(&"a".repeat(MAX_FILE_NAME_CHARS + 1))),
                "1..=",
            ),
            (with("text", text("bell\u{7}")), "unprintable"),
            (with("text", text("   \n")), "no text"),
            (
                with("text", text(&"x".repeat(MAX_DOCUMENT_BYTES + 1))),
                "KiB",
            ),
            (with("text", ComponentDataValue::Number(1.)), "string"),
        ] {
            match checked(&bad, &family) {
                Err(Refusal::Refused(message)) => {
                    assert!(message.contains(why), "{why}: {message}");
                }
                other => panic!("{why}: {other:?}"),
            }
        }
        let ComponentDataValue::Object(mut fields) = good.clone() else {
            unreachable!()
        };
        fields.push(("extra".into(), ComponentDataValue::Null));
        assert!(matches!(
            checked(&ComponentDataValue::Object(fields), &family),
            Err(Refusal::Refused(message)) if message.contains("unknown field")
        ));
        let size_ok = with("text", text(&"x".repeat(MAX_DOCUMENT_BYTES)));
        assert!(checked(&size_ok, &family).is_ok(), "the bound is inclusive");
        assert!(
            checked(&with("text", text("tab\there\r\n")), &family).is_err(),
            "a carriage return is not printable text"
        );
        assert!(checked(&with("text", text("tab\there\nüñí 日本")), &family).is_ok());
    }

    #[test]
    fn an_answer_for_an_older_request_is_stale_and_never_stored() {
        let mut family = family();
        family.ask("markdown", request(&["a"], &[0])).unwrap();
        let old = family.current().unwrap().generation();
        family
            .ask("markdown", request(&["a", "b"], &[0, 1]))
            .unwrap();
        let current = family.current().unwrap().generation();
        assert!(current > old);
        assert_eq!(
            checked(&answer(old as f64, |_, value| value), &family),
            Err(Refusal::Stale)
        );
        let document = checked(&answer(current as f64, |_, value| value), &family).unwrap();
        assert!(!family.store(7, old, document.clone()), "an old generation");
        assert!(!family.store(8, current, document.clone()), "another load");
        assert!(matches!(family.state(), HandoffState::Preparing { .. }));
        assert!(family.store(7, current, document));
        assert!(matches!(family.state(), HandoffState::Ready { .. }));
    }

    #[test]
    fn asking_again_for_the_same_request_keeps_the_answer_and_unloading_removes_the_format() {
        let mut family = family();
        assert_eq!(family.ask("markdown", request(&["a"], &[0])), Ok(true));
        let generation = family.current().unwrap().generation();
        let document = checked(&answer(generation as f64, |_, value| value), &family).unwrap();
        assert!(family.store(7, generation, document));
        assert_eq!(family.ask("markdown", request(&["a"], &[0])), Ok(false));
        assert!(matches!(family.state(), HandoffState::Ready { .. }));
        assert_eq!(
            family.ask("markdown", request(&["a", "b"], &[0, 1])),
            Ok(true)
        );
        assert!(matches!(family.state(), HandoffState::Preparing { .. }));
        assert!(family.ask("html", request(&["a"], &[0])).is_err());

        family.unload("formatter");
        assert_eq!(family.state(), HandoffState::Unavailable);
        assert!(
            family.current().is_none(),
            "the request went with the format"
        );
    }

    #[test]
    fn two_plugins_may_provide_different_formats_but_not_the_same_one() {
        let mut family = family();
        family
            .register("other", 9, "plain", "Plain text", "text/plain")
            .unwrap();
        assert_eq!(family.formats().len(), 2);
        let refusal = family
            .register("third", 10, "markdown", "Markdown again", "text/markdown")
            .unwrap_err();
        assert!(refusal.contains("`formatter`"), "{refusal}");
        assert!(
            family
                .register("third", 10, "x", "X", "application/json")
                .is_err(),
            "a handoff is text"
        );
        family.unload("formatter");
        assert_eq!(family.formats().len(), 1, "the other plugin's format stays");
    }

    #[test]
    fn a_failure_is_shown_and_only_forgetting_it_asks_again() {
        let mut family = family();
        family.ask("markdown", request(&["a"], &[0])).unwrap();
        let generation = family.current().unwrap().generation();
        assert!(family.fail(7, generation, "it threw".to_owned()));
        assert!(matches!(
            family.state(),
            HandoffState::Failed { message, .. } if message == "it threw"
        ));
        assert_eq!(
            family.ask("markdown", request(&["a"], &[0])),
            Ok(false),
            "a failure is not retried in a loop"
        );
        family.forget();
        assert_eq!(family.ask("markdown", request(&["a"], &[0])), Ok(true));
    }
}
