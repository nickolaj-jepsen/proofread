//! The host/plugin background-analyzer boundary: the request one run gives an
//! analyzer, the result it answers with, and who owns either.
//!
//! An analyzer is its own contribution family. A plugin declares one or more
//! analyzers through [`ANALYZER_HOST_FUNCTION`] and answers runs through a
//! native [`ANALYZER_COMPONENT`] host element, exactly as a handoff format
//! answers through its own element. The example package is
//! `fixtures/analyzer-plugin`; read its header beside this page.
//!
//! This is a trusted contract, not a sandbox: an analyzer is plugin code the
//! reviewer approved (or that ships with Proofread), and it runs with the
//! plugin's other access. What the contract does is keep its *vocabulary*
//! small, so a cooperating analyzer cannot reach beyond it by accident.
//!
//! # What an analyzer can and cannot do
//!
//! It can read one comparison and answer with **findings**, **withdrawals** of
//! findings it contributed before, and **coverage marks**. It has no operation
//! to select a finding for a destination (GitHub or an agent handoff), to
//! choose a verdict, to submit, reply or export, or to touch a finding or mark
//! that is not its own. Its findings arrive private,
//! attributed to it and in the selection like any other finding (the reviewer
//! may leave one out of a destination); its marks go through the same rule
//! as every other mark, so a mark by the reviewer or by Proofread's automatic
//! rule is never replaced and coverage that is Off records nothing.
//!
//! # Starting a run
//!
//! Only the reviewer starts a run, with the *Run `<title>`* button of the Plugin
//! runs view in the list column. A run is one request to one
//! analyzer about one comparison of one review; it proceeds in the background
//! and the reviewer keeps working. A plugin is offered only while it is loaded:
//! bundled plugins always, manually installed ones once approved, none after
//! they are disabled.
//!
//! # The request: `proofread.analyzer-request/1`
//!
//! The host calls the analyzer's function with `(request, contract, document)`:
//! the request's generation, the contract version, and one JSON text.
//!
//! ```text
//! { "schema": "proofread.analyzer-request/1",
//!   "request": <generation>,            // echo it in the answer
//!   "run": 3,                           // the run's number within the review
//!   "analyzer": "<the id you declared>",
//!   "review": { "source": "...", "id": "..." },
//!   "repository": { ... },              // as in proofread.handoff-request/1
//!   "revisions": { ... },               // as in proofread.handoff-request/1
//!   "comparison": { "id": "...",
//!                   "original": { "id": "...", "label": "main" },
//!                   "modified": { "id": "...", "label": "topic" } },
//!   "limits": { "files": 500, "side_bytes": 262144, "request_bytes": 4194304,
//!               "findings": 100, "withdrawals": 100, "revisions": 25,
//!               "marks": 1000,
//!               "finding_chars": 8000, "key_chars": 128 },
//!   "files_total": 7, "files_omitted": 0,
//!   "files": [ { "file": "<file id>", "path": "src/a.rs",
//!                "old_path": null | "src/old.rs",
//!                "status": "added" | "deleted" | "modified" | "renamed" | "mode-changed",
//!                "original": <side> | null, "modified": <side> | null } ] }
//!
//! <side> = { "path": "...", "content": "text", "text": "...", "lines": 12 }
//!        | { "path": "...", "content": "binary", "media_type": "...", "bytes": 80 }
//!        | { "path": "...", "content": "not-loaded", "media_type": "...",
//!            "size": 1234 | null }
//!        | { "path": "...", "content": "omitted", "reason": "...", "bytes": 300000 }
//! ```
//!
//! A side is `null` when the file does not exist there (an added file has no
//! original). `text` is the content the workspace has loaded, exactly. A side
//! the workspace has *not* loaded is `not-loaded` and carries no text: the
//! analyzer must not guess at it. A side larger than `side_bytes` or beyond the
//! `request_bytes` budget is `omitted`, and a comparison of more than `files`
//! files lists the first `files` of them and says how many it left out. Nothing
//! in the request is a token, an account, a local path or another review's
//! data, and it holds no finding, selection or coverage of the reviewer's.
//!
//! # The answer: `proofread.analyzer-result/1`
//!
//! The analyzer returns `null` while it is not ready (the host asks again each
//! time the plugin view renders, so call `cx.notify()` when the answer is
//! ready), or one object, and only these fields:
//!
//! ```text
//! { "schema": "proofread.analyzer-result/1", "request": <generation>,
//!   "findings": [ { "key": "unused-import:src/a.rs",
//!                   "text": "What you noticed.",
//!                   "scope": "comparison" | "file" | "line",
//!                   "file": "<file id>",                  // file and line scopes
//!                   "side": "original" | "modified",      // line scope
//!                   "line": 42 } ],                       // line scope, one-based
//!   "withdraw": [ "unused-import:src/b.rs" ],             // keys you no longer stand by
//!   "coverage": [ { "file": "<file id>" } ] }
//! ```
//!
//! `findings`, `withdraw` and `coverage` may each be absent, so every result
//! written before `withdraw` existed is still valid under the same schema.
//!
//! # Updating and withdrawing your own findings
//!
//! The `key` is yours to choose and must be stable: it names one observation
//! across runs. A finding is yours only if *your plugin* contributed it under
//! that key; the host looks keys up per plugin, so another plugin's key, or a
//! finding the reviewer wrote, can never be named by you.
//!
//! * **Update.** Offer a key you contributed before with different words or a
//!   different place and the host *replaces* that finding's words and place,
//!   and attributes it to this run, **only if the reviewer has not touched it**.
//!   Touched means the reviewer edited it, removed it, or it was sent (or an
//!   attempt to send it is not confirmed). Leaving it out of a destination's
//!   selection, or putting it back, does not touch it.
//!   A touched finding stays exactly as the reviewer has it, and the run's
//!   record says that you now say something else, which the reviewer can read in
//!   Inspect. Offering the same words and place again changes nothing and is
//!   not an effect.
//! * **Withdraw.** List the keys of findings you no longer stand by in
//!   `withdraw`. Withdrawing is explicit: a finding missing from `findings` is
//!   *never* withdrawn by absence, so a partial result, a failed run or a run
//!   that simply found nothing deletes nothing. An untouched finding is removed;
//!   a touched one is kept, and the run's record says so. A key you never
//!   contributed (including one only another plugin contributed) is refused as
//!   an item. A key the reviewer removed is already gone and changes nothing.
//!   A withdrawn key may be contributed again by a later run; a key the
//!   *reviewer* removed is not brought back by a rerun.
//! * At most [`MAX_REVISIONS_PER_RUN`] findings may be updated or withdrawn by
//!   one run: each keeps the finding as it was, in full, so the reviewer can
//!   undo the run, and the rest are refused as items.
//!
//! The reviewer can inspect each run and undo it as one action. Undoing a run
//! reverses only what is still attributable to it and never changes anything
//! already sent to GitHub.
//!
//! The host refuses the **whole** result, writing nothing and saying so, when
//! it is not an object; has an unknown or missing top-level field; its `schema`
//! is not the one above; `request` is not the current run's; `findings`,
//! `withdraw` or `coverage` is not an array; there are more than
//! [`MAX_RESULT_FINDINGS`] findings, [`MAX_RESULT_WITHDRAWALS`] withdrawals or
//! [`MAX_RESULT_MARKS`] coverage entries.
//!
//! Otherwise each item stands alone, and one that breaks the contract is
//! refused **item by item**, with its position and the reason shown to the
//! reviewer, while the rest are applied. A finding is refused when it has an
//! unknown or missing field; its `key` is empty, longer than [`MAX_KEY_CHARS`]
//! characters, has a control character or leading or trailing space, or repeats
//! an earlier key of the same result; its `text` is empty, longer than
//! [`MAX_TEXT_CHARS`] characters or holds a control character other than
//! newline and tab; its `scope` is unknown or does not fit its fields; its
//! `file` is not in the comparison; or its line target is not a real line of
//! that side of that file (a side that is missing, binary or not loaded has no
//! lines to name). A withdrawal is refused when it is not a string, is not a
//! valid key (as for a finding), repeats an earlier withdrawal, or is also the
//! `key` of a finding the same result offers (it cannot both stand and be
//! withdrawn). A coverage entry is refused when its `file` is not in the
//! comparison.
//!
//! # Ownership and staleness
//!
//! An analyzer belongs to one plugin load (the session token the host issued).
//! Two analyzers with the same id are refused, naming both. A run belongs to
//! the analyzer it was started on: unloading or disabling the plugin drops its
//! pending runs, and an answer is accepted only from the load that owns the
//! analyzer and only for the generation it was asked. Whether an accepted answer
//! is still wanted is not this module's decision: the application writes it only
//! if the review on screen is still at the comparison the run was started on,
//! and otherwise discards it and says so.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_shell::{ComponentDataValue, HostArguments, HostError, HostResult, HostValue};
use proofread_comparison::Side;
use proofread_review::{
    ChangedFile, Comparison, Content, FileId, FileSide, FileStatus, FindingTarget,
    HandoffRepository, HandoffRevisions, MAX_FINDING_CHARS, MAX_KEY_CHARS,
};
use serde_json::{Value, json};

use crate::bridge::BridgeState;
use crate::handoff::{repository_json, revisions_json};

/// The `HostModule` function a plugin calls to declare an analyzer.
pub const ANALYZER_HOST_FUNCTION: &str = "register_analyzer";

/// The native component a plugin constructs with its analysis function.
pub const ANALYZER_COMPONENT: &str = "AnalyzerRunner";

/// The schema string an analyzer request carries.
pub const ANALYZER_REQUEST_SCHEMA: &str = "proofread.analyzer-request/1";

/// The schema string an analyzer result must carry.
pub const ANALYZER_RESULT_SCHEMA: &str = "proofread.analyzer-result/1";

/// The contract version passed to the analysis function.
pub const ANALYZER_CONTRACT_VERSION: u32 = 1;

/// The most files a request lists.
pub const MAX_REQUEST_FILES: usize = 500;

/// The most bytes of one side's text a request carries.
pub const MAX_SIDE_BYTES: usize = 256 * 1024;

/// The most bytes of text a request carries over all its sides.
pub const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;

/// The most findings one result may offer.
pub const MAX_RESULT_FINDINGS: usize = 100;

/// The most withdrawals one result may offer.
pub const MAX_RESULT_WITHDRAWALS: usize = 100;

/// The most findings one run may update or withdraw. Each keeps the finding as
/// it was so the run can be undone; the application refuses the rest as items.
pub const MAX_REVISIONS_PER_RUN: usize = 25;

/// The most coverage entries one result may offer.
pub const MAX_RESULT_MARKS: usize = 1_000;

/// The most characters one finding's text may hold.
pub const MAX_TEXT_CHARS: usize = MAX_FINDING_CHARS;

/// How many refusal messages a result keeps to show; the count is kept whole.
pub const MAX_REFUSAL_NOTES: usize = 5;

const MAX_ANALYZER_ID: usize = 64;
const MAX_ANALYZER_TITLE: usize = 64;

/// One analyzer a plugin declared while loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Analyzer {
    id: String,
    title: String,
    plugin: String,
}

impl Analyzer {
    /// The analyzer's stable identity.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name the reviewer reads, such as `Style checks`.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The plugin that provides it, so the analyzer's source can be inspected.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }
}

/// What one run is about: the review, the revisions and the comparison, as they
/// were when the reviewer started it.
#[derive(Clone, Debug)]
pub struct AnalysisSubject {
    /// The run's number within its review.
    pub run: u64,
    /// The review's source identity.
    pub source: String,
    /// The review's identity.
    pub review: String,
    /// The repository, as the handoff contract states it.
    pub repository: HandoffRepository,
    /// The pinned revisions.
    pub revisions: HandoffRevisions,
    /// The comparison on screen. A result is validated against exactly this.
    pub comparison: Comparison,
}

/// One finding an analyzer offered, already checked against the comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContributedFinding {
    /// The plugin's stable key for the observation.
    pub key: String,
    /// The words, as the plugin wrote them.
    pub text: String,
    /// Where it is, built from the comparison the run was started on.
    pub target: FindingTarget,
}

/// What an analyzer answered, once every item was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalyzerResult {
    /// The findings that kept the contract, in the order offered.
    pub findings: Vec<ContributedFinding>,
    /// The keys it withdraws, each once, that are not also offered as findings.
    pub withdrawals: Vec<String>,
    /// The files it asks to cover, each once.
    pub marks: Vec<FileId>,
    /// Why items were refused, at most [`MAX_REFUSAL_NOTES`] of them.
    pub refused: Vec<String>,
    /// How many items were refused, shown or not.
    pub refused_total: usize,
}

/// How a run ended, as far as the host can tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnalysisOutcome {
    /// The analyzer answered and the answer kept the contract.
    Answered(AnalyzerResult),
    /// The analyzer failed, did not answer in time, or its answer was refused
    /// as a whole.
    Failed(String),
    /// The run was dropped before an answer: its plugin was unloaded.
    Dropped(String),
}

/// A run that ended, for the application to apply or discard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalysisEnd {
    /// The generation the host asked it under.
    pub generation: u64,
    /// The run's number within its review.
    pub run: u64,
    /// The analyzer that was asked, as it was declared.
    pub analyzer: Analyzer,
    /// How it ended.
    pub outcome: AnalysisOutcome,
}

struct OwnedAnalyzer {
    analyzer: Analyzer,
    session: u64,
}

struct ActiveRun {
    generation: u64,
    run: u64,
    analyzer: String,
    json: String,
    comparison: Comparison,
}

/// What a surface needs to ask an analyzer about its pending run.
#[derive(Clone, Debug)]
pub(crate) struct PendingAsk {
    pub(crate) generation: u64,
    pub(crate) json: String,
}

/// Everything the analyzer family owns.
#[derive(Default)]
pub(crate) struct AnalyzerFamily {
    analyzers: Vec<OwnedAnalyzer>,
    generation: u64,
    runs: Vec<ActiveRun>,
    ends: Vec<AnalysisEnd>,
}

impl AnalyzerFamily {
    /// Declares an analyzer for the plugin currently loading.
    pub(crate) fn register(
        &mut self,
        plugin: &str,
        session: u64,
        id: &str,
        title: &str,
    ) -> Result<u64, String> {
        let id = id.trim();
        if id.is_empty()
            || id.len() > MAX_ANALYZER_ID
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
            || !id
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        {
            return Err(format!(
                "an analyzer id must be at most {MAX_ANALYZER_ID} lowercase letters, digits, \
                 `.`, `-` or `_`, and start with a letter or digit; got {id:?}"
            ));
        }
        let title = title.trim();
        if title.is_empty()
            || title.chars().count() > MAX_ANALYZER_TITLE
            || title.chars().any(char::is_control)
        {
            return Err(format!(
                "an analyzer needs a one-line title of at most {MAX_ANALYZER_TITLE} characters"
            ));
        }
        if let Some(held) = self
            .analyzers
            .iter()
            .find(|held| held.analyzer.id == id || held.analyzer.title == title)
        {
            return Err(format!(
                "the analyzer `{}` ({}) is already provided by `{}`; unload it before loading \
                 `{plugin}`",
                held.analyzer.id, held.analyzer.title, held.analyzer.plugin
            ));
        }
        self.analyzers.push(OwnedAnalyzer {
            analyzer: Analyzer {
                id: id.to_owned(),
                title: title.to_owned(),
                plugin: plugin.to_owned(),
            },
            session,
        });
        Ok(session)
    }

    /// Removes every analyzer `plugin` provided, dropping its pending runs.
    pub(crate) fn unload(&mut self, plugin: &str) {
        let gone: Vec<Analyzer> = self
            .analyzers
            .iter()
            .filter(|held| held.analyzer.plugin == plugin)
            .map(|held| held.analyzer.clone())
            .collect();
        self.analyzers.retain(|held| held.analyzer.plugin != plugin);
        let mut index = 0;
        while index < self.runs.len() {
            let Some(analyzer) = gone
                .iter()
                .find(|analyzer| analyzer.id == self.runs[index].analyzer)
            else {
                index += 1;
                continue;
            };
            let run = self.runs.remove(index);
            self.ends.push(AnalysisEnd {
                generation: run.generation,
                run: run.run,
                outcome: AnalysisOutcome::Dropped(
                    "the plugin was disabled or unloaded before it answered".to_owned(),
                ),
                analyzer: analyzer.clone(),
            });
        }
    }

    pub(crate) fn analyzers(&self) -> Vec<Analyzer> {
        self.analyzers
            .iter()
            .map(|held| held.analyzer.clone())
            .collect()
    }

    pub(crate) fn analyzer(&self, id: &str) -> Option<&Analyzer> {
        self.analyzers
            .iter()
            .map(|held| &held.analyzer)
            .find(|analyzer| analyzer.id == id)
    }

    /// The load session that owns the analyzer, or zero.
    pub(crate) fn session_of(&self, id: &str) -> u64 {
        self.analyzers
            .iter()
            .find(|held| held.analyzer.id == id)
            .map_or(0, |held| held.session)
    }

    /// Starts a run of `analyzer` about `subject`; returns its generation.
    pub(crate) fn start(
        &mut self,
        analyzer: &str,
        subject: &AnalysisSubject,
    ) -> Result<u64, String> {
        let Some(held) = self.analyzer(analyzer) else {
            return Err(format!("there is no analyzer `{analyzer}`"));
        };
        if self.runs.iter().any(|run| run.analyzer == analyzer) {
            return Err(format!("{} is already running", held.title));
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        let json = request_json(self.generation, analyzer, subject).to_string();
        self.runs.push(ActiveRun {
            generation: self.generation,
            run: subject.run,
            analyzer: analyzer.to_owned(),
            json,
            comparison: subject.comparison.clone(),
        });
        Ok(self.generation)
    }

    /// The pending run of `analyzer`, when the load `token` owns it.
    pub(crate) fn pending_for(&self, analyzer: &str, token: u64) -> Option<PendingAsk> {
        if token == 0 || self.session_of(analyzer) != token {
            return None;
        }
        self.runs
            .iter()
            .find(|run| run.analyzer == analyzer)
            .map(|run| PendingAsk {
                generation: run.generation,
                json: run.json.clone(),
            })
    }

    /// The generations and analyzers of the runs still waiting for an answer.
    pub(crate) fn pending(&self) -> Vec<(u64, String)> {
        self.runs
            .iter()
            .map(|run| (run.generation, run.analyzer.clone()))
            .collect()
    }

    /// Takes what an analyzer answered to the run `generation`. A late answer
    /// for a run that is gone, or from another load, changes nothing.
    pub(crate) fn answer(
        &mut self,
        token: u64,
        generation: u64,
        answer: Result<ComponentDataValue, String>,
    ) -> bool {
        let Some(index) = self
            .runs
            .iter()
            .position(|run| run.generation == generation)
        else {
            return false;
        };
        let analyzer = self.runs[index].analyzer.clone();
        if token == 0 || self.session_of(&analyzer) != token {
            return false;
        }
        let Some(declared) = self.analyzer(&analyzer).cloned() else {
            return false;
        };
        let run = self.runs.remove(index);
        let outcome = match answer {
            Err(message) => AnalysisOutcome::Failed(message),
            Ok(ComponentDataValue::Null) => {
                // Not ready yet: the run stays pending.
                self.runs.insert(index, run);
                return false;
            }
            Ok(value) => match validate_result(&value, run.generation, &run.comparison) {
                Ok(result) => AnalysisOutcome::Answered(result),
                Err(why) => AnalysisOutcome::Failed(format!("its result was refused: {why}")),
            },
        };
        self.ends.push(AnalysisEnd {
            generation,
            run: run.run,
            analyzer: declared,
            outcome,
        });
        true
    }

    /// Ends a run that was not answered in time.
    pub(crate) fn expire(&mut self, generation: u64, message: &str) -> bool {
        let Some(index) = self
            .runs
            .iter()
            .position(|run| run.generation == generation)
        else {
            return false;
        };
        let run = self.runs.remove(index);
        let Some(analyzer) = self.analyzer(&run.analyzer).cloned() else {
            return false;
        };
        self.ends.push(AnalysisEnd {
            generation,
            run: run.run,
            outcome: AnalysisOutcome::Failed(message.to_owned()),
            analyzer,
        });
        true
    }

    /// Takes the runs that ended since this was last asked.
    pub(crate) fn take_ends(&mut self) -> Vec<AnalysisEnd> {
        std::mem::take(&mut self.ends)
    }

    /// Whether any run ended and is waiting to be taken.
    pub(crate) fn has_ends(&self) -> bool {
        !self.ends.is_empty()
    }
}

fn status_token(status: FileStatus) -> &'static str {
    match status {
        FileStatus::Added => "added",
        FileStatus::Deleted => "deleted",
        FileStatus::Modified => "modified",
        FileStatus::Renamed => "renamed",
        FileStatus::ModeChanged => "mode-changed",
        _ => "modified",
    }
}

/// One side of a file as the request states it, within what is left of the
/// request's byte budget.
fn side_json(side: &FileSide, budget: &mut usize) -> Value {
    let Some(version) = side.version() else {
        return Value::Null;
    };
    let path = version.path();
    match version.content() {
        Content::Text(text) => {
            let bytes = text.len();
            if bytes > MAX_SIDE_BYTES {
                return json!({
                    "path": path, "content": "omitted", "bytes": bytes,
                    "reason": format!("larger than the {} KiB a side may carry", MAX_SIDE_BYTES / 1024),
                });
            }
            if bytes > *budget {
                return json!({
                    "path": path, "content": "omitted", "bytes": bytes,
                    "reason": "the request's total size limit was reached",
                });
            }
            *budget -= bytes;
            json!({
                "path": path, "content": "text", "text": text.as_ref(),
                "lines": text.lines().count(),
            })
        }
        Content::Artifact(artifact) => json!({
            "path": path, "content": "binary", "media_type": artifact.media_type(),
            "bytes": artifact.len(),
        }),
        Content::Unloaded(unloaded) => json!({
            "path": path, "content": "not-loaded", "media_type": unloaded.media_type(),
            "size": unloaded.size(),
        }),
    }
}

fn file_json(file: &ChangedFile, budget: &mut usize) -> Value {
    let old_path = match (file.original().version(), file.modified().version()) {
        (Some(original), Some(modified)) if original.path() != modified.path() => {
            Some(original.path().to_owned())
        }
        _ => None,
    };
    json!({
        "file": file.id().as_str(),
        "path": file.path(),
        "old_path": old_path,
        "status": status_token(file.status()),
        "original": side_json(file.original(), budget),
        "modified": side_json(file.modified(), budget),
    })
}

/// The request one run gives an analyzer, as the one JSON value it receives.
pub(crate) fn request_json(generation: u64, analyzer: &str, subject: &AnalysisSubject) -> Value {
    let comparison = &subject.comparison;
    let mut budget = MAX_REQUEST_BYTES;
    let files: Vec<Value> = comparison
        .files()
        .iter()
        .take(MAX_REQUEST_FILES)
        .map(|file| file_json(file, &mut budget))
        .collect();
    json!({
        "schema": ANALYZER_REQUEST_SCHEMA,
        "request": generation,
        "run": subject.run,
        "analyzer": analyzer,
        "review": { "source": subject.source, "id": subject.review },
        "repository": repository_json(&subject.repository),
        "revisions": revisions_json(&subject.revisions),
        "comparison": {
            "id": comparison.id().as_str(),
            "original": {
                "id": comparison.original().id().as_str(),
                "label": comparison.original().label(),
            },
            "modified": {
                "id": comparison.modified().id().as_str(),
                "label": comparison.modified().label(),
            },
        },
        "limits": {
            "files": MAX_REQUEST_FILES,
            "side_bytes": MAX_SIDE_BYTES,
            "request_bytes": MAX_REQUEST_BYTES,
            "findings": MAX_RESULT_FINDINGS,
            "withdrawals": MAX_RESULT_WITHDRAWALS,
            "revisions": MAX_REVISIONS_PER_RUN,
            "marks": MAX_RESULT_MARKS,
            "finding_chars": MAX_TEXT_CHARS,
            "key_chars": MAX_KEY_CHARS,
        },
        "files_total": comparison.files().len(),
        "files_omitted": comparison.files().len().saturating_sub(MAX_REQUEST_FILES),
        "files": files,
    })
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

fn whole_number(value: &ComponentDataValue) -> Option<u64> {
    match value {
        ComponentDataValue::Number(number)
            if number.is_finite() && number.fract() == 0. && *number >= 1. =>
        {
            Some(*number as u64)
        }
        _ => None,
    }
}

/// Why `text` is not printable text, when it is not.
fn unprintable(text: &str) -> Option<String> {
    text.chars()
        .find(|ch| {
            (ch.is_control() && !matches!(ch, '\n' | '\t')) || matches!(ch, '\u{FFFE}' | '\u{FFFF}')
        })
        .map(|ch| format!("the unprintable character U+{:04X}", ch as u32))
}

/// Checks the form of a key, offered or withdrawn.
fn check_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.chars().count() > MAX_KEY_CHARS
        || key.chars().any(char::is_control)
        || key.trim() != key
    {
        return Err(format!(
            "`key` must be 1 to {MAX_KEY_CHARS} characters with no control character and no \
             space at either end"
        ));
    }
    Ok(())
}

/// Checks one finding of a result. The error is the reason, without position.
fn check_finding(
    item: &ComponentDataValue,
    comparison: &Comparison,
    seen: &mut Vec<String>,
) -> Result<ContributedFinding, String> {
    let ComponentDataValue::Object(fields) = item else {
        return Err(format!("must be an object, got {}", describe(item)));
    };
    for (name, _) in fields {
        if !["key", "text", "scope", "file", "side", "line"].contains(&name.as_str()) {
            return Err(format!("has unknown field `{name}`"));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    };
    let string = |name: &str| -> Result<Option<String>, String> {
        match field(name) {
            None => Ok(None),
            Some(ComponentDataValue::String(text)) => Ok(Some(text.clone())),
            Some(other) => Err(format!(
                "`{name}` must be a string, got {}",
                describe(other)
            )),
        }
    };
    let required = |name: &str| -> Result<String, String> {
        string(name)?.ok_or_else(|| format!("is missing `{name}`"))
    };

    let key = required("key")?;
    check_key(&key)?;
    let text = required("text")?;
    if text.trim().is_empty() {
        return Err("`text` is empty".to_owned());
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!("`text` is longer than {MAX_TEXT_CHARS} characters"));
    }
    if let Some(bad) = unprintable(&text) {
        return Err(format!("`text` holds {bad}"));
    }
    let scope = required("scope")?;
    let forbid = |names: &[&str]| -> Result<(), String> {
        match names.iter().find(|name| field(name).is_some()) {
            Some(name) => Err(format!("a `{scope}` finding takes no `{name}`")),
            None => Ok(()),
        }
    };
    let target = match scope.as_str() {
        "comparison" => {
            forbid(&["file", "side", "line"])?;
            FindingTarget::Comparison
        }
        "file" => {
            forbid(&["side", "line"])?;
            let file = required("file")?;
            FindingTarget::file(comparison, &FileId::new(file.clone()))
                .ok_or_else(|| format!("`file` {file:?} is not in this comparison"))?
        }
        "line" => {
            let file = required("file")?;
            let side = required("side")?;
            let side = Side::from_token(&side)
                .ok_or_else(|| format!("`side` must be `original` or `modified`, got {side:?}"))?;
            let line = match field("line") {
                None => return Err("is missing `line`".to_owned()),
                Some(value) => whole_number(value).ok_or_else(|| {
                    format!(
                        "`line` must be a whole number from 1, got {}",
                        describe(value)
                    )
                })? as usize,
            };
            let id = FileId::new(file.clone());
            let changed = comparison
                .file(&id)
                .ok_or_else(|| format!("`file` {file:?} is not in this comparison"))?;
            FindingTarget::line(comparison, &id, side, line).ok_or_else(|| {
                let lines = match match side {
                    Side::Original => changed.original(),
                    Side::Modified => changed.modified(),
                }
                .version()
                .map(|version| version.content())
                {
                    Some(Content::Text(text)) => {
                        format!("that side has {} lines", text.lines().count())
                    }
                    Some(_) => "that side has no loaded text".to_owned(),
                    None => "that side does not exist".to_owned(),
                };
                format!(
                    "line {line} is not a line of the {} side of {}: {lines}",
                    side.token(),
                    changed.path()
                )
            })?
        }
        other => {
            return Err(format!(
                "`scope` must be `comparison`, `file` or `line`, got {other:?}"
            ));
        }
    };
    if seen.contains(&key) {
        return Err(format!(
            "`key` {key:?} was already used by an earlier finding of this result"
        ));
    }
    seen.push(key.clone());
    Ok(ContributedFinding { key, text, target })
}

/// Validates one analyzer answer against the run it should answer.
///
/// An `Err` refuses the whole result; refused items are listed in the `Ok`.
pub(crate) fn validate_result(
    value: &ComponentDataValue,
    generation: u64,
    comparison: &Comparison,
) -> Result<AnalyzerResult, String> {
    let ComponentDataValue::Object(fields) = value else {
        return Err(format!(
            "the result must be an object, got {}",
            describe(value)
        ));
    };
    for (name, _) in fields {
        if !["schema", "request", "findings", "withdraw", "coverage"].contains(&name.as_str()) {
            return Err(format!("the result has unknown field `{name}`"));
        }
    }
    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    };
    match field("schema") {
        Some(ComponentDataValue::String(schema)) if schema == ANALYZER_RESULT_SCHEMA => {}
        Some(ComponentDataValue::String(schema)) => {
            return Err(format!(
                "the result's schema is `{schema}`, expected `{ANALYZER_RESULT_SCHEMA}`"
            ));
        }
        _ => return Err("the result is missing its `schema` string".to_owned()),
    }
    match field("request") {
        Some(value) => match whole_number(value) {
            Some(number) if number == generation => {}
            Some(number) => {
                return Err(format!(
                    "the result answers request {number}, not the current run's request \
                     {generation}"
                ));
            }
            None => {
                return Err(format!(
                    "`request` must be the request's whole number, got {}",
                    describe(value)
                ));
            }
        },
        None => return Err("the result is missing `request`".to_owned()),
    }
    let list = |name: &str, most: usize| -> Result<&[ComponentDataValue], String> {
        match field(name) {
            None => Ok(&[]),
            Some(ComponentDataValue::Array(items)) if items.len() <= most => Ok(items),
            Some(ComponentDataValue::Array(items)) => Err(format!(
                "`{name}` has {} entries; at most {most} are accepted",
                items.len()
            )),
            Some(other) => Err(format!(
                "`{name}` must be an array, got {}",
                describe(other)
            )),
        }
    };
    let findings = list("findings", MAX_RESULT_FINDINGS)?;
    let withdraw = list("withdraw", MAX_RESULT_WITHDRAWALS)?;
    let coverage = list("coverage", MAX_RESULT_MARKS)?;

    let mut result = AnalyzerResult {
        findings: Vec::new(),
        withdrawals: Vec::new(),
        marks: Vec::new(),
        refused: Vec::new(),
        refused_total: 0,
    };
    let refuse = |result: &mut AnalyzerResult, message: String| {
        result.refused_total += 1;
        if result.refused.len() < MAX_REFUSAL_NOTES {
            result.refused.push(message);
        }
    };
    let mut keys = Vec::new();
    for (index, item) in findings.iter().enumerate() {
        match check_finding(item, comparison, &mut keys) {
            Ok(finding) => result.findings.push(finding),
            Err(why) => refuse(&mut result, format!("finding {}: {why}", index + 1)),
        }
    }
    for (index, item) in withdraw.iter().enumerate() {
        let checked = (|| -> Result<String, String> {
            let ComponentDataValue::String(key) = item else {
                return Err(format!("must be a key string, got {}", describe(item)));
            };
            check_key(key)?;
            if result.withdrawals.contains(key) {
                return Err(format!("{key:?} was already withdrawn by this result"));
            }
            if result.findings.iter().any(|finding| &finding.key == key) {
                return Err(format!(
                    "{key:?} is also offered as a finding of this result, so it cannot be \
                     withdrawn"
                ));
            }
            Ok(key.clone())
        })();
        match checked {
            Ok(key) => result.withdrawals.push(key),
            Err(why) => refuse(&mut result, format!("withdrawal {}: {why}", index + 1)),
        }
    }
    for (index, item) in coverage.iter().enumerate() {
        let checked = (|| -> Result<FileId, String> {
            let ComponentDataValue::Object(entries) = item else {
                return Err(format!("must be an object, got {}", describe(item)));
            };
            if let Some((name, _)) = entries.iter().find(|(name, _)| name != "file") {
                return Err(format!("has unknown field `{name}`"));
            }
            match entries.iter().find(|(name, _)| name == "file") {
                Some((_, ComponentDataValue::String(file))) => {
                    let id = FileId::new(file.clone());
                    comparison
                        .file(&id)
                        .map(|_| id)
                        .ok_or_else(|| format!("`file` {file:?} is not in this comparison"))
                }
                Some((_, other)) => {
                    Err(format!("`file` must be a string, got {}", describe(other)))
                }
                None => Err("is missing `file`".to_owned()),
            }
        })();
        match checked {
            Ok(id) => {
                if !result.marks.contains(&id) {
                    result.marks.push(id);
                }
            }
            Err(why) => refuse(&mut result, format!("coverage entry {}: {why}", index + 1)),
        }
    }
    Ok(result)
}

/// The host function a plugin calls to declare an analyzer.
pub(crate) fn register_analyzer(
    bridge: &Rc<RefCell<BridgeState>>,
    arguments: &HostArguments,
) -> HostResult {
    let id = arguments.string(0)?;
    let title = arguments.string(1)?;
    let session = bridge
        .borrow_mut()
        .register_analyzer(id, title)
        .map_err(HostError::new)?;
    Ok(HostValue::from(session))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::PinnedRevision;
    use proofread_review::{ComparisonId, HandoffComparison, Snapshot, SnapshotId};

    const BEFORE: &str = "one\ntwo\nthree\n";
    const AFTER: &str = "one\nTWO\nthree\nfour\n";

    fn comparison() -> Comparison {
        Comparison::new(
            ComparisonId::new("cmp/1"),
            Snapshot::new(SnapshotId::new("aaa"), "main"),
            Snapshot::new(SnapshotId::new("bbb"), "topic"),
            [
                ChangedFile::new(
                    FileId::new("a.txt"),
                    FileSide::present("a.txt", Content::text(BEFORE)),
                    FileSide::present("a.txt", Content::text(AFTER)),
                ),
                ChangedFile::new(
                    FileId::new("added.txt"),
                    FileSide::Missing,
                    FileSide::present("added.txt", Content::text("new\n")),
                ),
                ChangedFile::new(
                    FileId::new("logo.png"),
                    FileSide::present("logo.png", Content::artifact("image/png", "png", vec![1u8])),
                    FileSide::present("logo.png", Content::artifact("image/png", "png", vec![2u8])),
                ),
                ChangedFile::new(
                    FileId::new("big.dat"),
                    FileSide::present(
                        "big.dat",
                        Content::unloaded("application/octet-stream", "git/blob", 9_000_000),
                    ),
                    FileSide::present(
                        "big.dat",
                        Content::unloaded("application/octet-stream", "git/blob", 9_000_001),
                    ),
                ),
            ],
        )
    }

    fn subject(comparison: Comparison) -> AnalysisSubject {
        AnalysisSubject {
            run: 3,
            source: "git/repo".into(),
            review: "git/branch/main..topic".into(),
            repository: HandoffRepository::Local {
                name: "project".into(),
                remotes: Vec::new(),
            },
            revisions: HandoffRevisions {
                comparison: HandoffComparison::MergeBaseToHead,
                base: PinnedRevision::new("main", "aaa111"),
                head: PinnedRevision::new("topic", "bbb222"),
                merge_base: Some("aaa111".into()),
                since: None,
            },
            comparison,
        }
    }

    fn string(text: &str) -> ComponentDataValue {
        ComponentDataValue::String(text.to_owned())
    }

    fn number(value: f64) -> ComponentDataValue {
        ComponentDataValue::Number(value)
    }

    fn object(fields: &[(&str, ComponentDataValue)]) -> ComponentDataValue {
        ComponentDataValue::Object(
            fields
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn finding(fields: &[(&str, ComponentDataValue)]) -> ComponentDataValue {
        let mut all = vec![("key", string("k")), ("text", string("a note"))];
        all.extend(fields.iter().map(|(name, value)| (*name, value.clone())));
        // Later fields win, so a test replaces a default by repeating it.
        let mut merged: Vec<(&str, ComponentDataValue)> = Vec::new();
        for (name, value) in all {
            match merged.iter_mut().find(|(held, _)| *held == name) {
                Some(slot) => slot.1 = value,
                None => merged.push((name, value)),
            }
        }
        object(&merged)
    }

    fn result(
        findings: Vec<ComponentDataValue>,
        coverage: Vec<ComponentDataValue>,
    ) -> ComponentDataValue {
        object(&[
            ("schema", string(ANALYZER_RESULT_SCHEMA)),
            ("request", number(7.)),
            ("findings", ComponentDataValue::Array(findings)),
            ("coverage", ComponentDataValue::Array(coverage)),
        ])
    }

    fn check(value: &ComponentDataValue) -> Result<AnalyzerResult, String> {
        validate_result(value, 7, &comparison())
    }

    #[test]
    fn the_request_states_the_run_the_review_and_every_file_with_what_is_loaded() {
        let json = request_json(9, "lint", &subject(comparison()));
        assert_eq!(json["schema"], ANALYZER_REQUEST_SCHEMA);
        assert_eq!(json["request"], 9);
        assert_eq!(json["run"], 3);
        assert_eq!(json["analyzer"], "lint");
        assert_eq!(json["review"]["id"], "git/branch/main..topic");
        assert_eq!(json["revisions"]["head"]["id"], "bbb222");
        assert_eq!(json["comparison"]["id"], "cmp/1");
        assert_eq!(json["comparison"]["modified"]["label"], "topic");
        assert_eq!(json["files_total"], 4);
        assert_eq!(json["files_omitted"], 0);
        let files = json["files"].as_array().unwrap();
        assert_eq!(files[0]["file"], "a.txt");
        assert_eq!(files[0]["status"], "modified");
        assert_eq!(files[0]["original"]["content"], "text");
        assert_eq!(files[0]["original"]["text"], BEFORE);
        assert_eq!(files[0]["modified"]["lines"], 4);
        assert_eq!(files[1]["status"], "added");
        assert!(files[1]["original"].is_null());
        assert_eq!(files[2]["modified"]["content"], "binary");
        assert!(files[2]["modified"].get("text").is_none());
        assert_eq!(files[3]["original"]["content"], "not-loaded");
        assert_eq!(files[3]["original"]["size"], 9_000_000);
        assert!(files[3]["original"].get("text").is_none());
        assert_eq!(json["limits"]["findings"], MAX_RESULT_FINDINGS);
        let text = json.to_string();
        assert!(
            !text.contains("token") && !text.contains("selected"),
            "{text}"
        );
    }

    #[test]
    fn a_side_over_the_bound_or_the_budget_is_omitted_not_truncated() {
        let big = "x".repeat(MAX_SIDE_BYTES + 1);
        let files: Vec<ChangedFile> = (0..20)
            .map(|n| {
                ChangedFile::new(
                    FileId::new(format!("f{n}")),
                    FileSide::Missing,
                    FileSide::present(
                        format!("f{n}"),
                        Content::text(if n == 0 {
                            big.clone()
                        } else {
                            "y".repeat(MAX_SIDE_BYTES)
                        }),
                    ),
                )
            })
            .collect();
        let comparison = Comparison::new(
            ComparisonId::new("c"),
            Snapshot::new(SnapshotId::new("a"), "a"),
            Snapshot::new(SnapshotId::new("b"), "b"),
            files,
        );
        let json = request_json(1, "lint", &subject(comparison));
        let files = json["files"].as_array().unwrap();
        assert_eq!(files[0]["modified"]["content"], "omitted");
        assert_eq!(files[0]["modified"]["bytes"], MAX_SIDE_BYTES + 1);
        let text = files
            .iter()
            .filter(|file| file["modified"]["content"] == "text")
            .count();
        assert_eq!(text, MAX_REQUEST_BYTES / MAX_SIDE_BYTES);
        let last = files.last().unwrap();
        assert_eq!(last["modified"]["content"], "omitted");
        assert!(
            last["modified"]["reason"]
                .as_str()
                .unwrap()
                .contains("total")
        );
    }

    #[test]
    fn a_comparison_of_more_files_than_the_bound_lists_the_first_and_counts_the_rest() {
        let files: Vec<ChangedFile> = (0..MAX_REQUEST_FILES + 3)
            .map(|n| {
                ChangedFile::new(
                    FileId::new(format!("f{n}")),
                    FileSide::Missing,
                    FileSide::present(format!("f{n}"), Content::text("x")),
                )
            })
            .collect();
        let comparison = Comparison::new(
            ComparisonId::new("c"),
            Snapshot::new(SnapshotId::new("a"), "a"),
            Snapshot::new(SnapshotId::new("b"), "b"),
            files,
        );
        let json = request_json(1, "lint", &subject(comparison));
        assert_eq!(json["files"].as_array().unwrap().len(), MAX_REQUEST_FILES);
        assert_eq!(json["files_omitted"], 3);
        assert_eq!(json["files_total"], MAX_REQUEST_FILES + 3);
    }

    #[test]
    fn a_good_result_yields_targets_built_from_the_comparison() {
        let outcome = check(&result(
            vec![
                finding(&[("scope", string("comparison")), ("key", string("c"))]),
                finding(&[
                    ("scope", string("file")),
                    ("file", string("logo.png")),
                    ("key", string("f")),
                ]),
                finding(&[
                    ("scope", string("line")),
                    ("file", string("a.txt")),
                    ("side", string("modified")),
                    ("line", number(2.)),
                    ("key", string("l")),
                ]),
            ],
            vec![
                object(&[("file", string("a.txt"))]),
                object(&[("file", string("a.txt"))]),
                object(&[("file", string("big.dat"))]),
            ],
        ))
        .unwrap();
        assert_eq!(outcome.refused_total, 0);
        assert_eq!(outcome.findings.len(), 3);
        assert_eq!(outcome.findings[0].target, FindingTarget::Comparison);
        let FindingTarget::Line(file, line) = &outcome.findings[2].target else {
            panic!("a line target");
        };
        assert_eq!(file.path(), "a.txt");
        assert_eq!(
            (line.side(), line.line(), line.text()),
            (Side::Modified, 2, "TWO")
        );
        assert_eq!(
            outcome.marks,
            [FileId::new("a.txt"), FileId::new("big.dat")],
            "each file once"
        );
        assert!(
            check(&object(&[
                ("schema", string(ANALYZER_RESULT_SCHEMA)),
                ("request", number(7.))
            ]))
            .unwrap()
            .findings
            .is_empty()
        );
    }

    #[test]
    fn a_result_that_breaks_the_contract_as_a_whole_is_refused_with_the_reason() {
        let good = || {
            vec![
                ("schema", string(ANALYZER_RESULT_SCHEMA)),
                ("request", number(7.)),
            ]
        };
        let with = |extra: (&str, ComponentDataValue)| {
            let mut fields = good();
            fields.retain(|(name, _)| *name != extra.0);
            fields.push(extra);
            object(&fields)
        };
        let many =
            |count: usize, item: ComponentDataValue| ComponentDataValue::Array(vec![item; count]);
        for (bad, why) in [
            (number(1.), "must be an object"),
            (
                with(("schema", string("proofread.analyzer-result/2"))),
                "schema",
            ),
            (with(("schema", number(1.))), "schema"),
            (with(("request", number(6.))), "answers request 6"),
            (with(("request", string("7"))), "whole number"),
            (
                object(&[("schema", string(ANALYZER_RESULT_SCHEMA))]),
                "missing `request`",
            ),
            (object(&[("request", number(7.))]), "missing its `schema`"),
            (
                with(("verdict", string("approve"))),
                "unknown field `verdict`",
            ),
            (with(("findings", string("none"))), "must be an array"),
            (
                with((
                    "findings",
                    many(MAX_RESULT_FINDINGS + 1, ComponentDataValue::Null),
                )),
                "at most 100",
            ),
            (
                with((
                    "coverage",
                    many(MAX_RESULT_MARKS + 1, ComponentDataValue::Null),
                )),
                "at most 1000",
            ),
        ] {
            let refusal = check(&bad).unwrap_err();
            assert!(refusal.contains(why), "{why}: {refusal}");
        }
        assert!(
            check(&with((
                "findings",
                many(MAX_RESULT_FINDINGS, ComponentDataValue::Null)
            )))
            .is_ok(),
            "the bound is inclusive and a bad item is only refused"
        );
    }

    #[test]
    fn each_finding_rule_refuses_that_item_alone_and_says_which() {
        let line = |file: &str, side: &str, line: ComponentDataValue| {
            finding(&[
                ("scope", string("line")),
                ("file", string(file)),
                ("side", string(side)),
                ("line", line.clone()),
                ("key", string(&format!("{file}-{side}-{line:?}"))),
            ])
        };
        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        let cases = vec![
            (finding(&[("key", string(""))]), "`key` must be"),
            (
                finding(&[("key", string(&"k".repeat(MAX_KEY_CHARS + 1)))]),
                "`key` must be",
            ),
            (finding(&[("key", string(" padded"))]), "`key` must be"),
            (finding(&[("key", string("bell\u{7}"))]), "`key` must be"),
            (finding(&[("text", string("  \n"))]), "empty"),
            (finding(&[("text", string(&long))]), "longer than"),
            (finding(&[("text", string("bell\u{7}"))]), "U+0007"),
            (finding(&[("text", string("a\r\nb"))]), "U+000D"),
            (
                finding(&[("scope", string("everything"))]),
                "`scope` must be",
            ),
            (
                finding(&[("scope", string("comparison")), ("file", string("a.txt"))]),
                "takes no `file`",
            ),
            (finding(&[("scope", string("file"))]), "missing `file`"),
            (
                finding(&[("scope", string("file")), ("file", string("nope.txt"))]),
                "not in this comparison",
            ),
            (
                finding(&[
                    ("scope", string("file")),
                    ("file", string("a.txt")),
                    ("line", number(1.)),
                ]),
                "takes no `line`",
            ),
            (
                finding(&[
                    ("scope", string("line")),
                    ("file", string("a.txt")),
                    ("side", string("modified")),
                ]),
                "missing `line`",
            ),
            (line("a.txt", "left", number(1.)), "`side` must be"),
            (line("a.txt", "modified", number(0.)), "whole number"),
            (line("a.txt", "modified", number(1.5)), "whole number"),
            (line("a.txt", "modified", string("2")), "whole number"),
            (
                line("a.txt", "modified", number(5.)),
                "that side has 4 lines",
            ),
            (
                line("a.txt", "original", number(4.)),
                "that side has 3 lines",
            ),
            (line("added.txt", "original", number(1.)), "does not exist"),
            (line("logo.png", "modified", number(1.)), "no loaded text"),
            (line("big.dat", "modified", number(1.)), "no loaded text"),
            (
                line("nope.txt", "modified", number(1.)),
                "not in this comparison",
            ),
            (
                finding(&[("severity", string("high"))]),
                "unknown field `severity`",
            ),
            (string("not an object"), "must be an object"),
        ];
        for (bad, why) in cases {
            let outcome = check(&result(vec![bad.clone()], Vec::new())).unwrap();
            assert!(outcome.findings.is_empty(), "{bad:?}");
            assert_eq!(outcome.refused_total, 1, "{why}: {bad:?}");
            assert!(
                outcome.refused[0].starts_with("finding 1:"),
                "{:?}",
                outcome.refused
            );
            assert!(
                outcome.refused[0].contains(why),
                "{why}: {:?}",
                outcome.refused
            );
        }
    }

    #[test]
    fn a_repeated_key_and_a_refused_item_do_not_cost_the_good_ones() {
        let outcome = check(&result(
            vec![
                finding(&[("scope", string("comparison")), ("key", string("one"))]),
                finding(&[
                    ("scope", string("file")),
                    ("file", string("gone")),
                    ("key", string("two")),
                ]),
                finding(&[("scope", string("comparison")), ("key", string("one"))]),
                finding(&[("scope", string("comparison")), ("key", string("three"))]),
            ],
            vec![
                object(&[("file", string("gone"))]),
                object(&[("file", string("a.txt"))]),
                object(&[("path", string("a.txt"))]),
            ],
        ))
        .unwrap();
        let keys: Vec<_> = outcome.findings.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys, ["one", "three"]);
        assert_eq!(outcome.marks, [FileId::new("a.txt")]);
        assert_eq!(outcome.refused_total, 4);
        assert!(outcome.refused[0].starts_with("finding 2:"));
        assert!(outcome.refused[1].contains("already used"));
        assert!(outcome.refused[2].starts_with("coverage entry 1:"));
        assert!(outcome.refused[3].contains("unknown field `path`"));
    }

    fn with_withdrawals(
        findings: Vec<ComponentDataValue>,
        withdraw: Vec<ComponentDataValue>,
    ) -> ComponentDataValue {
        let ComponentDataValue::Object(mut fields) = result(findings, Vec::new()) else {
            unreachable!()
        };
        fields.push(("withdraw".to_owned(), ComponentDataValue::Array(withdraw)));
        ComponentDataValue::Object(fields)
    }

    #[test]
    fn a_result_without_withdrawals_is_still_valid_and_withdraws_nothing() {
        let outcome = check(&result(Vec::new(), Vec::new())).unwrap();
        assert!(outcome.withdrawals.is_empty());
    }

    #[test]
    fn withdrawals_are_keys_each_once_and_not_also_offered_as_findings() {
        let outcome = check(&with_withdrawals(
            vec![finding(&[
                ("scope", string("comparison")),
                ("key", string("keep")),
            ])],
            vec![
                string("gone"),
                string("gone"),
                string("keep"),
                number(3.),
                string(""),
                string(" padded"),
                string("other"),
            ],
        ))
        .unwrap();
        assert_eq!(outcome.withdrawals, ["gone", "other"]);
        assert_eq!(outcome.refused_total, 5);
        assert!(
            outcome.refused[0].starts_with("withdrawal 2:"),
            "{:?}",
            outcome.refused
        );
        assert!(outcome.refused[0].contains("already withdrawn"));
        assert!(outcome.refused[1].contains("cannot be withdrawn"));
        assert!(outcome.refused[2].contains("must be a key string"));
        assert!(outcome.findings.iter().any(|f| f.key == "keep"));
    }

    #[test]
    fn a_withdrawal_list_that_is_not_an_array_or_too_long_refuses_the_whole_result() {
        let ComponentDataValue::Object(mut fields) = result(Vec::new(), Vec::new()) else {
            unreachable!()
        };
        fields.push(("withdraw".to_owned(), string("not-a-list")));
        let why = check(&ComponentDataValue::Object(fields)).unwrap_err();
        assert!(why.contains("`withdraw` must be an array"), "{why}");
        let many = vec![string("k"); MAX_RESULT_WITHDRAWALS + 1];
        let why = check(&with_withdrawals(Vec::new(), many)).unwrap_err();
        assert!(why.contains("`withdraw` has"), "{why}");
    }

    #[test]
    fn only_a_few_refusals_are_kept_but_all_are_counted() {
        let bad = finding(&[("scope", string("nowhere"))]);
        let outcome = check(&result(vec![bad; 9], Vec::new())).unwrap();
        assert_eq!(outcome.refused_total, 9);
        assert_eq!(outcome.refused.len(), MAX_REFUSAL_NOTES);
    }

    fn family() -> AnalyzerFamily {
        let mut family = AnalyzerFamily::default();
        family.register("plugin.a", 7, "lint", "Lint").unwrap();
        family
    }

    #[test]
    fn a_run_is_answered_once_by_its_own_load_and_a_late_answer_changes_nothing() {
        let mut family = family();
        let generation = family.start("lint", &subject(comparison())).unwrap();
        assert_eq!(family.pending(), [(generation, "lint".to_owned())]);
        assert!(
            family.start("lint", &subject(comparison())).is_err(),
            "one run at a time"
        );
        let good = object(&[
            ("schema", string(ANALYZER_RESULT_SCHEMA)),
            ("request", number(generation as f64)),
        ]);
        assert!(
            !family.answer(8, generation, Ok(good.clone())),
            "another load"
        );
        assert!(
            !family.answer(7, generation, Ok(ComponentDataValue::Null)),
            "not ready"
        );
        assert_eq!(family.pending().len(), 1, "still waiting");
        assert!(family.answer(7, generation, Ok(good.clone())));
        assert!(!family.answer(7, generation, Ok(good)), "answered once");
        let ends = family.take_ends();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].run, 3);
        assert!(matches!(ends[0].outcome, AnalysisOutcome::Answered(_)));
        assert!(family.take_ends().is_empty());
    }

    #[test]
    fn a_failure_a_refusal_and_a_timeout_each_end_the_run_without_a_result() {
        let mut family = family();
        let first = family.start("lint", &subject(comparison())).unwrap();
        assert!(family.answer(7, first, Err("it threw".into())));
        let second = family.start("lint", &subject(comparison())).unwrap();
        assert!(family.answer(7, second, Ok(number(1.))));
        let third = family.start("lint", &subject(comparison())).unwrap();
        assert!(family.expire(third, "no answer within 60 s"));
        assert!(!family.expire(third, "again"));
        let ends = family.take_ends();
        let messages: Vec<_> = ends
            .iter()
            .map(|end| match &end.outcome {
                AnalysisOutcome::Failed(message) => message.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(messages[0], "it threw");
        assert!(messages[1].contains("its result was refused"));
        assert!(messages[2].contains("no answer within 60 s"));
    }

    #[test]
    fn unloading_a_plugin_drops_its_pending_run_and_keeps_another_plugins_analyzer() {
        let mut family = family();
        family.register("plugin.b", 9, "docs", "Docs").unwrap();
        let lint = family.start("lint", &subject(comparison())).unwrap();
        let docs = family.start("docs", &subject(comparison())).unwrap();
        family.unload("plugin.a");
        assert_eq!(family.analyzers().len(), 1);
        assert_eq!(family.pending(), [(docs, "docs".to_owned())]);
        let ends = family.take_ends();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].generation, lint);
        assert!(
            matches!(&ends[0].outcome, AnalysisOutcome::Dropped(why) if why.contains("unloaded"))
        );
        assert_eq!(ends[0].analyzer.title(), "Lint");
        let late = object(&[
            ("schema", string(ANALYZER_RESULT_SCHEMA)),
            ("request", number(lint as f64)),
        ]);
        assert!(
            !family.answer(7, lint, Ok(late)),
            "a late answer from the gone load"
        );
        assert!(family.take_ends().is_empty());
    }

    #[test]
    fn declarations_are_validated_and_a_duplicate_names_the_other_plugin() {
        let mut family = family();
        for (id, title) in [
            ("", "T"),
            ("Upper", "T"),
            ("-x", "T"),
            ("ok", ""),
            ("ok", "two\nlines"),
        ] {
            assert!(
                family.register("p", 1, id, title).is_err(),
                "{id:?} {title:?}"
            );
        }
        let refusal = family.register("plugin.b", 9, "lint", "Other").unwrap_err();
        assert!(refusal.contains("plugin.a"), "{refusal}");
        assert!(
            family.register("plugin.b", 9, "other", "Lint").is_err(),
            "one title, one analyzer"
        );
        assert!(family.register("plugin.b", 9, "other", "Other").is_ok());
    }
}
