//! The host/plugin file-filter boundary: the files a filter reads, the files it
//! answers that it keeps, and who owns either.
//!
//! A file filter is its own contribution family, beside grouping rather than an
//! extension of it: grouping organizes a review's outline of comparisons and is
//! limited to one owning plugin, while a filter narrows the changed-file list of
//! one branch review and several plugins may each provide filters. A plugin
//! declares filters through [`FILTER_HOST_FUNCTION`] and answers through a
//! native [`FILTER_COMPONENT`] host element. The workspace draws the list and the
//! control that chooses a filter; the plugin never draws either.
//!
//! # Declaring
//!
//! `register_file_filter(id, title)` returns the load token the plugin's
//! `FileFilter` element needs. The id is at most 64 lowercase letters, digits,
//! `.`, `-` or `_` and starts with a letter or digit; the title is at most 40
//! characters and is what the reviewer reads, always together with the name of
//! the plugin that provides it. A filter is keyed by its plugin and its id, so
//! two plugins may use the same id; the same plugin declaring one id twice is
//! refused.
//!
//! # The request: `proofread.file-filter-request/1`
//!
//! The host calls the plugin's function with `(request, contract, document)`: the
//! request's generation, the contract version (1) and one JSON text:
//!
//! ```text
//! { "schema": "proofread.file-filter-request/1", "request": <generation>,
//!   "filter": { "id": "tests-only", "title": "Tests only" },
//!   "comparison": "<comparison id>",
//!   "files": [ { "file": "<file id>", "path": "src/lib.rs",
//!                "old_path": "src/old.rs" | null,
//!                "status": "added" | "deleted" | "modified" | "renamed"
//!                          | "mode-changed" } ] }
//! ```
//!
//! It carries the changed files of the one comparison on screen, in the list's
//! order, and nothing else: no file content, no finding, no coverage, no
//! selection, no publication history, no account. At most
//! [`MAX_FILTER_FILES`] files, each id and path at most [`MAX_FILTER_TEXT`]
//! characters; a review beyond that is not offered to filters, and the workspace
//! says so.
//!
//! # The answer: `proofread.file-filter-result/1`
//!
//! `{ schema, request, keep }`: the generation echoed, and `keep`, an array of
//! the file ids the filter keeps. The function may return `null` while it is not
//! ready; the host asks again when the plugin's view renders. The host refuses
//! the answer, and the workspace shows all files and says why, when:
//!
//! - it is not an object, has an unknown or a missing field, or its `schema` is
//!   not `proofread.file-filter-result/1`;
//! - `request` is not a whole generation (an answer for an *older* request is
//!   stale and is dropped without changing anything);
//! - `keep` is not an array of strings, names a file id the request did not
//!   carry (an unknown file), names one twice, or is longer than the request's
//!   file list.
//!
//! The answer chooses which files are listed. It cannot select, hide from the
//! review, mark, send or change any file or finding: coverage, findings,
//! selections and the draft are the workspace's, and the total counts every file
//! of the review whatever a filter shows.
//!
//! # Ownership and staleness
//!
//! A filter belongs to one plugin load (the session token the host issued).
//! Unloading the plugin removes its filters and any request or answer that was
//! for one of them. An answer is stored only if it echoes the current generation
//! and comes from the load that owns the filter.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_shell::{ComponentDataValue, HostArguments, HostError, HostResult, HostValue};
use proofread_review::{Comparison, FileStatus};
use serde_json::json;

use crate::bridge::BridgeState;

/// The `HostModule` function a plugin calls to declare a file filter.
pub const FILTER_HOST_FUNCTION: &str = "register_file_filter";

/// The native component a plugin constructs with its filter function.
pub const FILTER_COMPONENT: &str = "FileFilter";

/// The schema string a filter request carries.
pub const FILTER_REQUEST_SCHEMA: &str = "proofread.file-filter-request/1";

/// The schema string a filter answer must carry.
pub const FILTER_RESULT_SCHEMA: &str = "proofread.file-filter-result/1";

/// The contract version both schemas belong to.
pub const FILTER_CONTRACT_VERSION: u32 = 1;

/// The most changed files one request describes.
pub const MAX_FILTER_FILES: usize = 1000;

/// The most characters a file id or path in a request may have.
pub const MAX_FILTER_TEXT: usize = 1024;

/// The longest filter identity.
const MAX_FILTER_ID: usize = 64;

/// The longest filter title.
pub const MAX_FILTER_TITLE: usize = 40;

/// One file filter a plugin declared while loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    id: String,
    title: String,
    plugin: String,
}

impl FileFilter {
    /// The filter's identity within its plugin.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name the reviewer reads, such as `Tests only`.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The plugin that provides it.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The filter's identity across plugins: the plugin and the filter id.
    pub fn key(&self) -> String {
        filter_key(&self.plugin, &self.id)
    }
}

fn filter_key(plugin: &str, id: &str) -> String {
    format!("{plugin}/{id}")
}

/// One changed file as a filter is told about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterFile {
    id: String,
    path: String,
    old_path: Option<String>,
    status: &'static str,
}

/// What a filter is asked about: the one comparison on screen and its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterSubject {
    comparison: String,
    files: Vec<FilterFile>,
}

impl FilterSubject {
    /// Describes `comparison`'s changed files, or says why a filter is not asked.
    pub fn of_comparison(comparison: &Comparison) -> Result<Self, String> {
        let too_long = |what: &str| {
            format!("a {what} is longer than the {MAX_FILTER_TEXT} characters a filter reads")
        };
        if comparison.files().len() > MAX_FILTER_FILES {
            return Err(format!(
                "this review has {} changed files; plugin filters read at most {MAX_FILTER_FILES}",
                comparison.files().len()
            ));
        }
        let id = comparison.id().as_str().to_owned();
        if id.chars().count() > MAX_FILTER_TEXT {
            return Err(too_long("comparison identity"));
        }
        let mut files = Vec::with_capacity(comparison.files().len());
        for file in comparison.files() {
            let file_id = file.id().as_str().to_owned();
            let path = file.path().to_owned();
            let old_path = match (file.original().version(), file.modified().version()) {
                (Some(original), Some(modified)) if original.path() != modified.path() => {
                    Some(original.path().to_owned())
                }
                _ => None,
            };
            if [Some(&file_id), Some(&path), old_path.as_ref()]
                .into_iter()
                .flatten()
                .any(|text| text.chars().count() > MAX_FILTER_TEXT)
            {
                return Err(too_long("file identity or path"));
            }
            files.push(FilterFile {
                id: file_id,
                path,
                old_path,
                status: match file.status() {
                    FileStatus::Added => "added",
                    FileStatus::Deleted => "deleted",
                    FileStatus::Renamed => "renamed",
                    FileStatus::ModeChanged => "mode-changed",
                    _ => "modified",
                },
            });
        }
        Ok(Self {
            comparison: id,
            files,
        })
    }

    /// The comparison the files belong to.
    pub fn comparison(&self) -> &str {
        &self.comparison
    }
}

/// What the filter family holds for the request that was last made.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterState {
    /// No filter was asked, or its request was forgotten.
    Idle,
    /// The filter was asked and has not answered.
    Preparing {
        /// The filter's key (`plugin/id`).
        key: String,
        /// The comparison it was asked about.
        comparison: String,
    },
    /// The filter answered and the host accepted the answer.
    Ready {
        /// The filter's key.
        key: String,
        /// The comparison the answer is for.
        comparison: String,
        /// The file ids it keeps, in the request's order.
        keep: Vec<String>,
    },
    /// The filter failed or its answer was refused.
    Failed {
        /// The filter's key.
        key: String,
        /// The comparison it was asked about.
        comparison: String,
        /// Why, in words.
        message: String,
    },
}

/// The request currently asked of a filter.
#[derive(Clone, Debug)]
pub(crate) struct FilterAsk {
    generation: u64,
    key: String,
    title: String,
    id: String,
    subject: FilterSubject,
}

impl FilterAsk {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// The request as the one JSON text the filter receives.
    pub(crate) fn json(&self) -> String {
        json!({
            "schema": FILTER_REQUEST_SCHEMA,
            "request": self.generation,
            "filter": { "id": self.id, "title": self.title },
            "comparison": self.subject.comparison,
            "files": self.subject.files.iter().map(|file| json!({
                "file": file.id,
                "path": file.path,
                "old_path": file.old_path,
                "status": file.status,
            })).collect::<Vec<_>>(),
        })
        .to_string()
    }
}

struct OwnedFilter {
    filter: FileFilter,
    session: u64,
}

enum Outcome {
    Kept(Vec<String>),
    Failed(String),
}

/// Everything the filter family owns.
#[derive(Default)]
pub(crate) struct FilterFamily {
    filters: Vec<OwnedFilter>,
    generation: u64,
    ask: Option<FilterAsk>,
    outcome: Option<Outcome>,
    /// How many answers were dropped because they were for an older request.
    dropped: usize,
}

impl FilterFamily {
    /// Declares a filter for the plugin currently loading.
    pub(crate) fn register(
        &mut self,
        plugin: &str,
        session: u64,
        id: &str,
        title: &str,
    ) -> Result<u64, String> {
        let id = id.trim();
        if id.is_empty()
            || id.len() > MAX_FILTER_ID
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
            || !id
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
            || id.chars().any(|ch| ch.is_ascii_uppercase())
        {
            return Err(format!(
                "a file filter id must be at most {MAX_FILTER_ID} lowercase letters, digits, \
                 `.`, `-` or `_`, and start with a letter or digit; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty()
            || title.chars().count() > MAX_FILTER_TITLE
            || title.chars().any(char::is_control)
        {
            return Err(format!(
                "a file filter needs a printable title of at most {MAX_FILTER_TITLE} characters"
            ));
        }
        if self
            .filters
            .iter()
            .any(|held| held.filter.plugin == plugin && held.filter.id == id)
        {
            return Err(format!(
                "`{plugin}` already declared the file filter `{id}`"
            ));
        }
        self.filters.push(OwnedFilter {
            filter: FileFilter {
                id: id.to_owned(),
                title: title.to_owned(),
                plugin: plugin.to_owned(),
            },
            session,
        });
        Ok(session)
    }

    /// Removes every filter `plugin` provided, and the request or answer that
    /// was for one of them.
    pub(crate) fn unload(&mut self, plugin: &str) {
        self.filters.retain(|held| held.filter.plugin != plugin);
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| self.get(&ask.key).is_none())
        {
            self.forget();
        }
    }

    pub(crate) fn filters(&self) -> Vec<FileFilter> {
        self.filters
            .iter()
            .map(|held| held.filter.clone())
            .collect()
    }

    fn get(&self, key: &str) -> Option<&OwnedFilter> {
        self.filters.iter().find(|held| held.filter.key() == key)
    }

    /// The filter a surface constructed with `id` and `token` answers for.
    pub(crate) fn for_surface(&self, id: &str, token: u64) -> Option<&FileFilter> {
        self.filters
            .iter()
            .find(|held| held.filter.id == id && held.session == token)
            .map(|held| &held.filter)
    }

    /// Asks the filter `key` about `subject`. Returns whether anything changed:
    /// asking again for what is already asked changes nothing.
    pub(crate) fn ask(&mut self, key: &str, subject: FilterSubject) -> Result<bool, String> {
        let Some(owned) = self.get(key) else {
            return Err(format!("there is no file filter `{key}`"));
        };
        let (id, title) = (owned.filter.id.clone(), owned.filter.title.clone());
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| ask.key == key && ask.subject == subject)
        {
            return Ok(false);
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.ask = Some(FilterAsk {
            generation: self.generation,
            key: key.to_owned(),
            title,
            id,
            subject,
        });
        self.outcome = None;
        Ok(true)
    }

    /// Forgets the request and whatever answered it. Returns whether there was
    /// anything to forget.
    pub(crate) fn forget(&mut self) -> bool {
        let held = self.ask.is_some() || self.outcome.is_some();
        self.generation = self.generation.wrapping_add(1).max(1);
        self.ask = None;
        self.outcome = None;
        held
    }

    pub(crate) fn current(&self) -> Option<&FilterAsk> {
        self.ask.as_ref()
    }

    pub(crate) fn is_settled(&self) -> bool {
        self.outcome.is_some()
    }

    fn owns(&self, token: u64, generation: u64) -> bool {
        token != 0
            && self.ask.as_ref().is_some_and(|ask| {
                ask.generation == generation
                    && self.get(&ask.key).is_some_and(|held| held.session == token)
            })
    }

    pub(crate) fn store(&mut self, token: u64, generation: u64, keep: Vec<String>) -> bool {
        if !self.owns(token, generation) {
            return false;
        }
        self.outcome = Some(Outcome::Kept(keep));
        true
    }

    pub(crate) fn fail(&mut self, token: u64, generation: u64, message: String) -> bool {
        if !self.owns(token, generation) {
            return false;
        }
        self.outcome = Some(Outcome::Failed(message));
        true
    }

    pub(crate) fn note_dropped(&mut self) {
        self.dropped += 1;
    }

    pub(crate) fn dropped(&self) -> usize {
        self.dropped
    }

    pub(crate) fn state(&self) -> FilterState {
        let Some(ask) = self.ask.as_ref() else {
            return FilterState::Idle;
        };
        let (key, comparison) = (ask.key.clone(), ask.subject.comparison.clone());
        match &self.outcome {
            None => FilterState::Preparing { key, comparison },
            Some(Outcome::Kept(keep)) => FilterState::Ready {
                key,
                comparison,
                keep: keep.clone(),
            },
            Some(Outcome::Failed(message)) => FilterState::Failed {
                key,
                comparison,
                message: message.clone(),
            },
        }
    }
}

/// Why a filter's answer was refused, or that it was stale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The answer is for an older request: dropped without a message.
    Stale,
    /// The answer breaks the contract.
    Refused(String),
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

/// Validates one filter answer against the request it should answer and returns
/// the file ids it keeps.
pub(crate) fn validate_answer(
    value: &ComponentDataValue,
    ask: &FilterAsk,
) -> Result<Vec<String>, Refusal> {
    let refused = |message: String| Refusal::Refused(message);
    let ComponentDataValue::Object(fields) = value else {
        return Err(refused(format!(
            "the filter answer must be an object, got {}",
            describe(value)
        )));
    };
    for (name, _) in fields {
        if !["schema", "request", "keep"].contains(&name.as_str()) {
            return Err(refused(format!(
                "the filter answer has unknown field `{name}`"
            )));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| refused(format!("the filter answer is missing `{name}`")))
    };
    match field("schema")? {
        ComponentDataValue::String(schema) if schema == FILTER_RESULT_SCHEMA => {}
        ComponentDataValue::String(schema) => {
            return Err(refused(format!(
                "the filter answer schema is `{schema}`, expected `{FILTER_RESULT_SCHEMA}`"
            )));
        }
        other => {
            return Err(refused(format!(
                "`schema` must be a string, got {}",
                describe(other)
            )));
        }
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
    let ComponentDataValue::Array(items) = field("keep")? else {
        return Err(refused(format!(
            "`keep` must be an array of file ids, got {}",
            describe(field("keep")?)
        )));
    };
    if items.len() > ask.subject.files.len() {
        return Err(refused(format!(
            "`keep` names {} files but the request had {}",
            items.len(),
            ask.subject.files.len()
        )));
    }
    let mut kept: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let ComponentDataValue::String(id) = item else {
            return Err(refused(format!(
                "`keep` must hold file ids as strings, got {}",
                describe(item)
            )));
        };
        if !ask.subject.files.iter().any(|file| &file.id == id) {
            return Err(refused(format!(
                "`keep` names a file the request did not carry: {id:?}"
            )));
        }
        if kept.contains(id) {
            return Err(refused(format!("`keep` names {id:?} more than once")));
        }
        kept.push(id.clone());
    }
    // Reported in the request's order, whatever order the plugin used.
    Ok(ask
        .subject
        .files
        .iter()
        .filter(|file| kept.contains(&file.id))
        .map(|file| file.id.clone())
        .collect())
}

/// The host function a plugin calls to declare a file filter.
pub(crate) fn register_filter(
    bridge: &Rc<RefCell<BridgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let session = bridge
        .borrow_mut()
        .register_file_filter(id, title)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn subject(paths: &[&str]) -> FilterSubject {
        FilterSubject {
            comparison: "cmp".into(),
            files: paths
                .iter()
                .enumerate()
                .map(|(at, path)| FilterFile {
                    id: format!("f{at}"),
                    path: (*path).into(),
                    old_path: None,
                    status: "modified",
                })
                .collect(),
        }
    }

    fn family() -> FilterFamily {
        let mut family = FilterFamily::default();
        family
            .register("plug", 7, "tests-only", "Tests only")
            .unwrap();
        family
    }

    fn string(text: &str) -> ComponentDataValue {
        ComponentDataValue::String(text.into())
    }

    fn answer(generation: f64, keep: &[&str]) -> ComponentDataValue {
        ComponentDataValue::Object(vec![
            ("schema".into(), string(FILTER_RESULT_SCHEMA)),
            ("request".into(), ComponentDataValue::Number(generation)),
            (
                "keep".into(),
                ComponentDataValue::Array(keep.iter().map(|id| string(id)).collect()),
            ),
        ])
    }

    fn asked(family: &mut FilterFamily, paths: &[&str]) -> FilterAsk {
        family.ask("plug/tests-only", subject(paths)).unwrap();
        family.current().unwrap().clone()
    }

    #[test]
    fn the_request_holds_only_the_comparison_and_its_files() {
        let mut family = family();
        let ask = asked(&mut family, &["a.rs", "tests/b.rs"]);
        let parsed: Value = serde_json::from_str(&ask.json()).unwrap();
        let mut keys: Vec<_> = parsed.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["comparison", "files", "filter", "request", "schema"],
            "nothing but the contract's fields"
        );
        assert_eq!(parsed["schema"], FILTER_REQUEST_SCHEMA);
        assert_eq!(parsed["request"], ask.generation());
        assert_eq!(parsed["files"][1]["path"], "tests/b.rs");
        assert_eq!(parsed["files"][1]["status"], "modified");
        let mut file_keys: Vec<_> = parsed["files"][0]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        file_keys.sort();
        assert_eq!(file_keys, ["file", "old_path", "path", "status"]);
    }

    #[test]
    fn an_answer_is_accepted_only_when_it_keeps_the_contract() {
        let mut family = family();
        let ask = asked(&mut family, &["a.rs", "tests/b.rs", "tests/c.rs"]);
        let generation = ask.generation() as f64;
        assert_eq!(
            validate_answer(&answer(generation, &["f2", "f1"]), &ask),
            Ok(vec!["f1".to_owned(), "f2".to_owned()]),
            "reported in the request's order"
        );
        assert_eq!(
            validate_answer(&answer(generation, &[]), &ask),
            Ok(Vec::new()),
            "keeping nothing is an answer"
        );
        let refusal = |value: ComponentDataValue, why: &str| match validate_answer(&value, &ask) {
            Err(Refusal::Refused(message)) => {
                assert!(message.contains(why), "{why}: {message}");
            }
            other => panic!("{why}: {other:?}"),
        };
        refusal(ComponentDataValue::Null, "must be an object");
        refusal(answer(generation, &["f9"]), "did not carry");
        refusal(answer(generation, &["f1", "f1"]), "more than once");
        refusal(
            answer(generation, &["f0", "f1", "f2", "f2"]),
            "names 4 files",
        );
        let with = |name: &str, replacement: ComponentDataValue| {
            let ComponentDataValue::Object(fields) = answer(generation, &["f1"]) else {
                unreachable!()
            };
            ComponentDataValue::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| {
                        if key == name {
                            (key, replacement.clone())
                        } else {
                            (key, value)
                        }
                    })
                    .collect(),
            )
        };
        refusal(
            with("schema", string("proofread.file-filter-result/2")),
            "schema",
        );
        refusal(with("schema", ComponentDataValue::Null), "must be a string");
        refusal(
            with("request", ComponentDataValue::Number(1.5)),
            "whole request",
        );
        refusal(with("request", string("1")), "whole request");
        refusal(with("keep", string("f1")), "array");
        refusal(
            with(
                "keep",
                ComponentDataValue::Array(vec![ComponentDataValue::Number(1.)]),
            ),
            "as strings",
        );
        let ComponentDataValue::Object(mut fields) = answer(generation, &["f1"]) else {
            unreachable!()
        };
        fields.push(("extra".into(), ComponentDataValue::Null));
        refusal(ComponentDataValue::Object(fields), "unknown field");
        let ComponentDataValue::Object(mut fields) = answer(generation, &["f1"]) else {
            unreachable!()
        };
        fields.retain(|(name, _)| name != "keep");
        refusal(ComponentDataValue::Object(fields), "missing `keep`");
    }

    #[test]
    fn an_answer_for_an_older_request_is_stale_and_never_stored() {
        let mut family = family();
        let old = asked(&mut family, &["a.rs", "tests/b.rs"]);
        let current = asked(&mut family, &["a.rs", "tests/b.rs", "tests/c.rs"]);
        assert!(current.generation() > old.generation());
        assert_eq!(
            validate_answer(&answer(old.generation() as f64, &["f1"]), &current),
            Err(Refusal::Stale)
        );
        assert!(
            !family.store(7, old.generation(), vec!["f1".into()]),
            "old generation"
        );
        assert!(
            !family.store(8, current.generation(), vec!["f1".into()]),
            "another load"
        );
        assert!(matches!(family.state(), FilterState::Preparing { .. }));
        assert!(family.store(7, current.generation(), vec!["f1".into()]));
        assert!(matches!(
            family.state(),
            FilterState::Ready { keep, comparison, .. } if keep == ["f1"] && comparison == "cmp"
        ));
    }

    #[test]
    fn asking_again_for_the_same_files_changes_nothing_and_unloading_removes_the_filter() {
        let mut family = family();
        assert_eq!(family.ask("plug/tests-only", subject(&["a"])), Ok(true));
        let generation = family.current().unwrap().generation();
        assert!(family.store(7, generation, vec![]));
        assert_eq!(family.ask("plug/tests-only", subject(&["a"])), Ok(false));
        assert!(matches!(family.state(), FilterState::Ready { .. }));
        assert_eq!(
            family.ask("plug/tests-only", subject(&["a", "b"])),
            Ok(true)
        );
        assert!(matches!(family.state(), FilterState::Preparing { .. }));
        assert!(family.ask("plug/other", subject(&["a"])).is_err());
        family.unload("plug");
        assert_eq!(family.state(), FilterState::Idle);
        assert!(family.filters().is_empty());
    }

    #[test]
    fn several_plugins_keep_their_own_filters_and_a_failure_is_not_retried_in_a_loop() {
        let mut family = family();
        family
            .register("other", 9, "tests-only", "Tests only")
            .unwrap();
        family.register("other", 9, "docs", "Docs").unwrap();
        assert_eq!(family.filters().len(), 3);
        assert!(
            family.register("other", 9, "docs", "Docs again").is_err(),
            "one id once per plugin"
        );
        let keys: Vec<_> = family.filters().iter().map(FileFilter::key).collect();
        assert_eq!(keys, ["plug/tests-only", "other/tests-only", "other/docs"]);
        assert_eq!(family.for_surface("docs", 9).unwrap().plugin(), "other");
        assert!(
            family.for_surface("docs", 7).is_none(),
            "another load's token"
        );
        family.ask("other/docs", subject(&["a"])).unwrap();
        let generation = family.current().unwrap().generation();
        assert!(family.fail(9, generation, "it threw".into()));
        assert!(matches!(
            family.state(),
            FilterState::Failed { message, .. } if message == "it threw"
        ));
        assert_eq!(family.ask("other/docs", subject(&["a"])), Ok(false));
        family.unload("plug");
        assert_eq!(family.filters().len(), 2, "the other plugin's filters stay");
        assert!(matches!(family.state(), FilterState::Failed { .. }));
    }

    #[test]
    fn a_declaration_is_checked() {
        let mut family = FilterFamily::default();
        for (id, title) in [
            ("", "T"),
            ("Upper", "T"),
            ("-dash", "T"),
            ("has space", "T"),
            ("ok", ""),
            ("ok", "bell\u{7}"),
        ] {
            assert!(
                family.register("p", 1, id, title).is_err(),
                "{id:?} {title:?}"
            );
        }
        assert!(
            family
                .register("p", 1, "ok", &"x".repeat(MAX_FILTER_TITLE + 1))
                .is_err()
        );
        assert!(
            family
                .register("p", 1, "ok", &"x".repeat(MAX_FILTER_TITLE))
                .is_ok()
        );
    }
}
