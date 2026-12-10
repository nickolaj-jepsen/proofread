//! A provider's review set: the reviews of a source, or the one review a link
//! opens.
//!
//! `proofread.forge-reviews/2`: `{schema, request, provider, reviews}`, with at
//! most 16 reviews `{id, title, context, description?, revisions?,
//! comparisons}`, each comparison `{id, original, modified, files, later?,
//! files_note?}` and each file an object `{path, original_path?,
//! original_mode?, modified_mode?, original, modified}` or a compact row
//! `[path, original_path, original, modified]`. A side is `null`, approved
//! content `{media, schema, encoding, bytes}` (canonical base64, see
//! [`crate::wire`]), a response the host fetched `{response}`, or, in a row,
//! `[mode, identity]` read later from the comparison's `later` templates.
//! `proofread.forge-reviews/1` (one number per byte) is no longer read.
//!
//! Provider identities are namespaced into the review model's own
//! (`forge/<provider>/review/<id>`), bounded and never duplicated, so the
//! review core sees no forge-specific objects.

use proofread_comparison::PinnedRevision;
use proofread_review::{
    ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, Review, ReviewId,
    ReviewMetadata, ReviewRevision, ReviewSet, ReviewSourceId, SideFacts, Snapshot, SnapshotId,
};
use proofread_review_id::{ReviewSource, SourceProvenance};

use crate::fetch::{BodyUse, ProviderResponse};
use crate::fields::{
    MAX_PATH, MAX_REVISION_ID, MAX_REVISION_NAME, identity, is_media_type, optional, text,
    validate_path,
};
use crate::value::{Request, Value, as_array, as_object, as_string, describe, field, only};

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
pub const REVIEWS_SCHEMA: &str = "proofread.forge-reviews/2";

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
pub const MAX_FILES: usize = 300;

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

/// Validates one supplied review set against the request it answers and
/// translates it into the review model, as the source titled `title`.
///
/// Every identity is validated, every string and collection is bounded, text
/// content becomes review text, and any other content keeps its declared media
/// type, schema, and bytes. A side may refer to one of the `responses` the
/// host fetched for this request. A value that does not match the contract is
/// refused with a message naming where it was wrong; nothing is truncated or
/// guessed.
pub(crate) fn translate_reviews(
    value: &Value,
    request: &Request,
    title: &str,
    responses: &[ProviderResponse],
) -> Result<ReviewSet, String> {
    let fields = as_object(value, "the review set")?;
    only(
        fields,
        &["schema", "request", "provider", "reviews"],
        "the review set",
    )?;

    let schema = as_string(field(fields, "schema", "the review set")?, "schema")?;
    if schema != REVIEWS_SCHEMA {
        return Err(format!(
            "the review set schema is `{schema}`, expected `{REVIEWS_SCHEMA}`"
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
            title,
            SourceProvenance::Extension,
        ),
        translated,
    ))
}

/// Translates one review's comparison, naming its place in any refusal.
fn translate_comparison(
    value: &Value,
    at: &str,
    request: &Request,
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
        validate_path(&template.replace(PATH_MARK, "x"))
            .map_err(|problem| format!("{at} {name}: {problem}"))?;
        Ok(template.to_owned())
    };
    let accept = optional(fields, "accept")
        .map(|value| as_string(value, &format!("{at} accept")))
        .transpose()?;
    if let Some(accept) = accept
        && !is_media_type(accept)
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
        validate_path(&expanded).map_err(|problem| format!("{at} {name} read path: {problem}"))?;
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

/// What one side's response holds, as review content, when the host reads a
/// side the review named to be read later: text, opaque bytes, or a
/// description of a side too large to keep.
pub fn fetched_content(response: &ProviderResponse) -> Content {
    let Some(body) = response.body.as_deref() else {
        return Content::unloaded_unknown_size(Content::TEXT_MEDIA_TYPE, Content::TEXT_SCHEMA);
    };
    let text = std::str::from_utf8(body).ok();
    let (media, schema) = match text {
        Some(_) => (Content::TEXT_MEDIA_TYPE, Content::TEXT_SCHEMA),
        None => (BLOB_MEDIA, BLOB_SCHEMA),
    };
    if body.len() > MAX_SIDE_BYTES {
        return Content::unloaded(media, schema, body.len() as u64);
    }
    match text {
        Some(text) => Content::text(text),
        None => Content::artifact(media, schema, body.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Operation;

    /// A request as the host asks it: what the answer must echo, and the title
    /// of the source the reviews are read as.
    struct Asked {
        request: Request<'static>,
        title: &'static str,
    }

    impl Asked {
        fn generation(&self) -> u64 {
            self.request.generation
        }

        fn provider(&self) -> &str {
            self.request.provider
        }
    }

    /// The fixture provider's first request for its source's reviews.
    fn fixture() -> Asked {
        Asked {
            request: Request {
                generation: 1,
                provider: "fixture-forge",
                operation: Operation::Other,
            },
            title: "Fixture forge",
        }
    }

    /// A request to open a pull request of the GitHub provider.
    fn github() -> Asked {
        Asked {
            request: Request {
                generation: 1,
                provider: "github",
                operation: Operation::Other,
            },
            title: "GitHub",
        }
    }

    fn translate_result(value: &Value, asked: &Asked) -> Result<ReviewSet, String> {
        translate_reviews(value, &asked.request, asked.title, &[])
    }

    fn translate_with(
        value: &Value,
        asked: &Asked,
        responses: &[ProviderResponse],
    ) -> Result<ReviewSet, String> {
        translate_reviews(value, &asked.request, asked.title, responses)
    }

    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn array(values: Vec<Value>) -> Value {
        Value::Array(values)
    }

    fn string(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    fn number(value: f64) -> Value {
        Value::Number(value)
    }

    fn side(media: &str, schema: &str, content: &[u8]) -> Value {
        object(vec![
            ("media", string(media)),
            ("schema", string(schema)),
            ("encoding", string(crate::wire::CONTENT_ENCODING_BASE64)),
            ("bytes", string(&crate::wire::encode(content))),
        ])
    }

    fn absent() -> Value {
        Value::Null
    }

    fn file(path: &str, original: Value, modified: Value) -> Value {
        object(vec![
            ("path", string(path)),
            ("original", original),
            ("modified", modified),
        ])
    }

    fn comparison(id: &str, files: Vec<Value>) -> Value {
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

    fn review(id: &str, comparisons: Vec<Value>) -> Value {
        object(vec![
            ("id", string(id)),
            ("title", string("Add the fixture forge reviews")),
            ("context", string("octo/proofread · open · main ← fixture")),
            ("comparisons", array(comparisons)),
        ])
    }

    fn result(request: &Asked, reviews: Vec<Value>) -> Value {
        object(vec![
            ("schema", string(REVIEWS_SCHEMA)),
            ("request", number(request.generation() as f64)),
            ("provider", string(request.provider())),
            ("reviews", array(reviews)),
        ])
    }

    fn text_side(text: &str) -> Value {
        side(
            Content::TEXT_MEDIA_TYPE,
            Content::TEXT_SCHEMA,
            text.as_bytes(),
        )
    }

    fn artifact_side(content: &[u8]) -> Value {
        side(
            "application/vnd.proofread.review-record",
            "proofread.review-record/1",
            content,
        )
    }

    #[test]
    fn a_supplied_result_is_translated_into_common_reviews_and_comparisons() {
        let request = fixture();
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
        let request = fixture();
        let value = result(&request, vec![]);
        let set = translate_result(&value, &request).expect("no reviews is a real answer");
        assert!(set.is_empty());
        assert_eq!(set.source().title(), "Fixture forge");
    }

    #[test]
    fn a_result_answering_another_generation_or_provider_is_refused() {
        let request = fixture();
        let mut stale = result(&request, vec![]);
        if let Value::Object(fields) = &mut stale {
            fields[1].1 = number(request.generation() as f64 + 1.);
        }
        let error = translate_result(&stale, &request).expect_err("a late answer is refused");
        assert!(error.contains("generation"), "{error}");

        let mut other = result(&request, vec![]);
        if let Value::Object(fields) = &mut other {
            fields[2].1 = string("another-forge");
        }
        let error = translate_result(&other, &request).expect_err("another provider is refused");
        assert!(error.contains("another provider"), "{error}");

        let mut wrong_schema = result(&request, vec![]);
        if let Value::Object(fields) = &mut wrong_schema {
            fields[0].1 = string("proofread.forge-reviews/1");
        }
        let error = translate_result(&wrong_schema, &request).expect_err("version is enforced");
        assert!(error.contains(REVIEWS_SCHEMA), "{error}");
    }

    #[test]
    fn malformed_or_unknown_fields_are_refused_with_their_place_named() {
        let request = fixture();

        let mut unknown = result(&request, vec![]);
        if let Value::Object(fields) = &mut unknown {
            fields.push(("extra".to_owned(), Value::Null));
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
        let request = fixture();
        let oversized = vec![b'x'; proofread_comparison::MAX_ARTIFACT_SIDE_BYTES + 1];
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
            error.contains(&proofread_comparison::MAX_ARTIFACT_SIDE_BYTES.to_string()),
            "{error}"
        );
    }

    #[test]
    fn provider_identities_are_namespaced_bounded_and_never_duplicated() {
        let request = fixture();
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
        let request = github();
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

        let set = translate_with(&renamed(Some("src/old.rs")), &request, &responses)
            .expect("a rename names both paths");
        let file = &set.reviews()[0].comparisons()[0].files()[0];
        assert_eq!(file.status(), proofread_review::FileStatus::Renamed);
        assert_eq!(file.original().version().unwrap().path(), "src/old.rs");
        assert_eq!(file.modified().version().unwrap().path(), "src/new.rs");

        let set = translate_with(&renamed(None), &request, &responses)
            .expect("a file with no previous path is an ordinary modification");
        let file = &set.reviews()[0].comparisons()[0].files()[0];
        assert_eq!(file.status(), proofread_review::FileStatus::Modified);
    }

    #[test]
    fn a_file_side_may_refer_to_a_response_the_host_fetched() {
        let request = github();
        let by_ref = |id: &str| object(vec![("response", string(id))]);
        let review = |original: Value, modified: Value| {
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
        let set = translate_with(&review(by_ref("o0"), by_ref("m0")), &request, &responses)
            .expect("both sides resolve");
        let file = &set.reviews()[0].comparisons()[0].files()[0];
        let original = file.original().version().expect("original").content();
        assert_eq!(original.as_text(), Some("fn old() {}\n"));
        let modified = file.modified().version().expect("modified").content();
        assert_eq!(modified.media_type(), "application/octet-stream");

        let set = translate_with(&review(Value::Null, by_ref("big")), &request, &responses)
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
            let error =
                translate_with(&review(Value::Null, value), &request, &responses).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        let text_request = vec![ProviderResponse {
            body_use: BodyUse::Text,
            ..content_response("t", 200, Some(b"x".to_vec()))
        }];
        assert!(
            translate_with(&review(Value::Null, by_ref("t")), &request, &text_request)
                .unwrap_err()
                .contains("requested as text")
        );
    }

    #[test]
    fn a_review_carries_its_description_and_named_revisions() {
        let request = github();
        let mut review = review("octo/proofread#12", vec![]);
        let Value::Object(fields) = &mut review else {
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

    fn with_modes(file: Value, extra: Vec<(&str, Value)>) -> Value {
        let Value::Object(mut fields) = file else {
            unreachable!("a file is an object")
        };
        fields.extend(
            extra
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value)),
        );
        Value::Object(fields)
    }

    fn translate_one_file(file: Value) -> Result<Comparison, String> {
        let request = fixture();
        let value = result(
            &request,
            vec![review(
                "octo/proofread#12",
                vec![comparison("c", vec![file])],
            )],
        );
        translate_result(&value, &request).map(|set| set.reviews()[0].comparisons()[0].clone())
    }

    fn comparison_with_note(note: Option<Value>) -> Result<Comparison, String> {
        let request = fixture();
        let mut value = comparison("c", vec![file("a.txt", text_side("a\n"), text_side("b\n"))]);
        if let (Some(note), Value::Object(fields)) = (note, &mut value) {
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
    fn with_later(comparison: Value) -> Value {
        let Value::Object(mut fields) = comparison else {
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
        Value::Object(fields)
    }

    fn later_side(mode: Option<&str>, identity: Option<&str>) -> Value {
        let cell = |value: Option<&str>| value.map_or(absent(), string);
        array(vec![cell(mode), cell(identity)])
    }

    fn row(path: &str, original_path: Option<&str>, original: Value, modified: Value) -> Value {
        array(vec![
            string(path),
            original_path.map_or(absent(), string),
            original,
            modified,
        ])
    }

    fn translate_rows(rows: Vec<Value>) -> Result<Comparison, String> {
        let request = fixture();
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
        let request = fixture();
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
            let Value::Object(mut fields) =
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
                vec![review("octo/proofread#12", vec![Value::Object(fields)])],
            );
            let refused = translate_result(&value, &request).expect_err("a bad template");
            assert!(refused.contains("later"), "{template}: {refused}");
        }
    }
}
