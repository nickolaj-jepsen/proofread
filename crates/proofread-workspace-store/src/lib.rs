use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use proofread_atomic_file::{read_bounded, replace_atomically};
use proofread_comparison::{BranchComparisonMode, ReviewFacts, ReviewPreset, ReviewShape};
use serde::{Deserialize, Serialize};

/// Version 3 is the same document with a host on the repositories that are on
/// another machine. A document that names none is written as version 2, so a
/// workspace that never left this machine is the file earlier builds wrote.
const STATE_VERSION: u32 = 3;

const LOCAL_STATE_VERSION: u32 = 2;

/// The oldest document version this build still reads. Version 1 is the same
/// document without a review.
const OLDEST_STATE_VERSION: u32 = 1;

const MAX_SAVED_CHANGE: usize = 1_000_000;

const MAX_STATE_BYTES: usize = 256 * 1024;

const MAX_STATE_TEXT: usize = 4096;

/// It matches the in-memory navigation list (`MAX_KNOWN_REPOSITORIES`): a
/// picker that remembers more than the workspace can show would have entries
/// nothing ever selects.
const MAX_RECENT_REPOSITORIES: usize = 8;

const MAX_HIDDEN_REFS: usize = 256;

const MAX_HIDDEN_PREFIXES: usize = 64;

const MAX_CLOSED_FOLDERS: usize = 64;

const MIN_SANE_HISTORY_WIDTH_REM: f32 = 1.;

const MAX_SANE_HISTORY_WIDTH_REM: f32 = 200.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceStore {
    path: PathBuf,
}

impl WorkspaceStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> SavedWorkspace {
        let Some(text) = read_bounded(&self.path, MAX_STATE_BYTES) else {
            return SavedWorkspace::default();
        };
        let Ok(document) = serde_json::from_str::<Document>(&text) else {
            return SavedWorkspace::default();
        };
        if !(OLDEST_STATE_VERSION..=STATE_VERSION).contains(&document.version) {
            return SavedWorkspace::default();
        }
        document.into_saved()
    }

    pub fn save(&self, saved: &SavedWorkspace) -> std::io::Result<()> {
        let mut document = Document::from_saved(saved);
        let mut text = serde_json::to_string_pretty(&document).map_err(std::io::Error::other)?;
        // Each repository's eyes and folders are bounded, but all of them
        // together may not fit: the least recent repositories forget theirs
        // first, so the rest of the document is still remembered.
        let mut forgetting = document.recent_repositories.len();
        while text.len() > MAX_STATE_BYTES && forgetting > 0 {
            forgetting -= 1;
            let entry = &mut document.recent_repositories[forgetting];
            if entry.hidden_refs.is_empty()
                && entry.hidden_prefixes.is_empty()
                && entry.closed_folders.is_empty()
            {
                continue;
            }
            entry.hidden_refs.clear();
            entry.hidden_prefixes.clear();
            entry.closed_folders.clear();
            text = serde_json::to_string_pretty(&document).map_err(std::io::Error::other)?;
        }
        if text.len() > MAX_STATE_BYTES {
            return Err(std::io::Error::other(
                "the workspace state exceeded its own read bound",
            ));
        }
        replace_atomically(&self.path, text.as_bytes())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedWorkspace {
    recents: Vec<SavedRepository>,
    active: Option<SavedWorktree>,
    history_width_rem: Option<f32>,
    sidebar_width_rem: Option<f32>,
    sidebar_collapsed: bool,
    single_file: bool,
    split: bool,
    hide_whitespace: bool,
    review: Option<SavedReview>,
}

impl SavedWorkspace {
    pub fn new(
        recents: Vec<SavedRepository>,
        active: Option<SavedWorktree>,
        history_width_rem: Option<f32>,
    ) -> Self {
        let mut seen: Vec<String> = Vec::new();
        let mut unique = Vec::new();
        for entry in recents {
            // A location that cannot be written back exactly is not remembered:
            // the file is read by path, so a lossy one would reopen something
            // else or nothing at all.
            if entry.worktree.to_str().is_none()
                || seen
                    .iter()
                    .any(|repository| repository == entry.repository())
            {
                continue;
            }
            seen.push(entry.repository().to_owned());
            unique.push(entry);
        }
        unique.truncate(MAX_RECENT_REPOSITORIES);
        Self {
            recents: unique,
            active: active.filter(|active| active.worktree.to_str().is_some()),
            // A width this owner measured itself is kept inside the bounds the
            // file allows rather than dropped: the write path must always
            // produce a document this build can read back.
            history_width_rem: history_width_rem
                .filter(|width| width.is_finite())
                .map(|width| width.clamp(MIN_SANE_HISTORY_WIDTH_REM, MAX_SANE_HISTORY_WIDTH_REM)),
            sidebar_width_rem: None,
            sidebar_collapsed: false,
            single_file: false,
            split: false,
            hide_whitespace: false,
            review: None,
        }
    }

    pub fn with_reading(mut self, single_file: bool, split: bool) -> Self {
        self.single_file = single_file;
        self.split = split;
        self
    }

    pub fn single_file(&self) -> bool {
        self.single_file
    }

    pub fn split(&self) -> bool {
        self.split
    }

    pub fn with_whitespace_hidden(mut self, hidden: bool) -> Self {
        self.hide_whitespace = hidden;
        self
    }

    pub fn whitespace_hidden(&self) -> bool {
        self.hide_whitespace
    }

    pub fn with_sidebar(mut self, width_rem: Option<f32>, collapsed: bool) -> Self {
        self.sidebar_width_rem = width_rem
            .filter(|width| width.is_finite())
            .map(|width| width.clamp(MIN_SANE_HISTORY_WIDTH_REM, MAX_SANE_HISTORY_WIDTH_REM));
        self.sidebar_collapsed = collapsed;
        self
    }

    pub fn sidebar_width_rem(&self) -> Option<f32> {
        self.sidebar_width_rem
    }

    pub fn sidebar_collapsed(&self) -> bool {
        self.sidebar_collapsed
    }

    pub fn with_review(mut self, review: Option<SavedReview>) -> Self {
        self.review = review;
        self
    }

    pub fn review(&self) -> Option<&SavedReview> {
        self.review.as_ref()
    }

    pub fn recents(&self) -> &[SavedRepository] {
        &self.recents
    }

    pub fn active_worktree(&self) -> Option<&Path> {
        self.active.as_ref().map(|active| active.worktree())
    }

    pub fn active_host(&self) -> Option<&str> {
        self.active.as_ref().and_then(SavedWorktree::host)
    }

    pub fn active_repository(&self) -> Option<&str> {
        self.active.as_ref().map(SavedWorktree::repository)
    }

    pub fn history_width_rem(&self) -> Option<f32> {
        self.history_width_rem
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRepository {
    repository: String,
    name: String,
    worktree: PathBuf,
    host: Option<String>,
    hidden_refs: BTreeSet<String>,
    hidden_prefixes: BTreeSet<String>,
    closed_folders: BTreeSet<String>,
}

impl SavedRepository {
    pub fn new(
        repository: impl Into<String>,
        name: impl Into<String>,
        worktree: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repository: repository.into(),
            name: name.into(),
            worktree: absolute_checkout(worktree.into()),
            host: None,
            hidden_refs: BTreeSet::new(),
            hidden_prefixes: BTreeSet::new(),
            closed_folders: BTreeSet::new(),
        }
    }

    /// The same repository as it is on the host `alias`: the checkout is a path
    /// there, never one to open on this machine.
    #[must_use]
    pub fn on_host(mut self, alias: impl Into<String>) -> Self {
        self.host = Some(alias.into());
        self
    }

    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    pub fn with_closed_folders(mut self, folders: impl IntoIterator<Item = String>) -> Self {
        self.closed_folders = folders
            .into_iter()
            .filter(|prefix| bounded(prefix))
            .take(MAX_CLOSED_FOLDERS)
            .collect();
        self
    }

    /// The sidebar folders the reviewer closed, by ref prefix, and the
    /// `+refs/tags/` entry that says the Tags section was opened.
    pub fn closed_folders(&self) -> &BTreeSet<String> {
        &self.closed_folders
    }

    pub fn with_hidden_refs(mut self, hidden: impl IntoIterator<Item = String>) -> Self {
        self.hidden_refs = hidden
            .into_iter()
            .filter(|name| bounded(name))
            .take(MAX_HIDDEN_REFS)
            .collect();
        self
    }

    pub fn with_hidden_prefixes(mut self, prefixes: impl IntoIterator<Item = String>) -> Self {
        self.hidden_prefixes = prefixes
            .into_iter()
            .filter(|prefix| bounded(prefix))
            .take(MAX_HIDDEN_PREFIXES)
            .collect();
        self
    }

    pub fn hidden_prefixes(&self) -> &BTreeSet<String> {
        &self.hidden_prefixes
    }

    pub fn hidden_refs(&self) -> &BTreeSet<String> {
        &self.hidden_refs
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn worktree(&self) -> &Path {
        &self.worktree
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedWorktree {
    repository: String,
    worktree: PathBuf,
    host: Option<String>,
}

impl SavedWorktree {
    pub fn new(repository: impl Into<String>, worktree: impl Into<PathBuf>) -> Self {
        Self {
            repository: repository.into(),
            worktree: absolute_checkout(worktree.into()),
            host: None,
        }
    }

    #[must_use]
    pub fn on_host(mut self, alias: impl Into<String>) -> Self {
        self.host = Some(alias.into());
        self
    }

    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    pub fn worktree(&self) -> &Path {
        &self.worktree
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRevision {
    name: String,
    id: String,
}

impl SavedRevision {
    pub fn new(name: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            id: id.into(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    fn fits(&self) -> bool {
        bounded(&self.name) && bounded(&self.id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedBranch {
    pub repository: String,
    pub target: SavedRevision,
    pub feature: SavedRevision,
    pub mode: BranchComparisonMode,
    pub on: Option<String>,
    pub shape: Option<ReviewShape>,
    pub facts: Option<ReviewFacts>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedPullRequest {
    pub provider: String,
    pub address: String,
    pub title: String,
    pub base: String,
    pub head: String,
    pub draft_source: String,
    pub draft_review: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedSubject {
    Branch(SavedBranch),
    PullRequest(SavedPullRequest),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedPlace {
    pub file: Option<String>,
    pub path: Option<String>,
    pub change: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedUpdate {
    pub from: (String, String),
    pub changed: Vec<String>,
    pub left: usize,
    pub covered_left: usize,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSince {
    pub from: String,
    pub commits: usize,
    pub rewritten: bool,
    pub shown: bool,
}

/// The commits of a branch review it is narrowed to: what `newest` holds that
/// `base`, the first parent of `oldest`, does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedCommits {
    pub base: String,
    pub oldest: String,
    pub newest: String,
}

const MAX_UPDATE_PATHS: usize = 50;
const MAX_UPDATE_TEXT: usize = 512;
const MAX_UPDATE_NOTES: usize = 4;

impl SavedUpdate {
    fn bounded(self) -> Option<Self> {
        let fits = |value: &String| !value.is_empty() && value.len() <= MAX_UPDATE_TEXT;
        if !bounded(&self.from.0) || !bounded(&self.from.1) {
            return None;
        }
        Some(Self {
            changed: self
                .changed
                .into_iter()
                .filter(|path| fits(path))
                .take(MAX_UPDATE_PATHS)
                .collect(),
            notes: self
                .notes
                .into_iter()
                .filter(|note| fits(note))
                .take(MAX_UPDATE_NOTES)
                .collect(),
            ..self
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedReview {
    subject: SavedSubject,
    place: SavedPlace,
    update: Option<SavedUpdate>,
    tab: Option<String>,
    since: Option<SavedSince>,
    commits: Option<SavedCommits>,
}

impl SavedReview {
    pub fn new(subject: SavedSubject, place: SavedPlace) -> Option<Self> {
        let fits = match &subject {
            SavedSubject::Branch(branch) => {
                bounded(&branch.repository)
                    && branch.target.fits()
                    && branch.feature.fits()
                    && branch.on.as_deref().is_none_or(bounded)
                    && branch.shape.as_ref().is_none_or(|shape| {
                        shape.oldest.as_deref().is_none_or(bounded)
                            && shape.reviewed_on.as_deref().is_none_or(short_enough)
                    })
                    && branch.facts.as_ref().is_none_or(|facts| {
                        facts.subject.as_deref().is_none_or(short_enough)
                            && facts.author.as_deref().is_none_or(short_enough)
                    })
            }
            SavedSubject::PullRequest(pull) => {
                bounded(&pull.provider)
                    && bounded(&pull.address)
                    && pull.title.len() <= MAX_STATE_TEXT
                    && bounded(&pull.base)
                    && bounded(&pull.head)
                    && bounded(&pull.draft_source)
                    && bounded(&pull.draft_review)
            }
        };
        if !fits {
            return None;
        }
        let place_fits =
            place.file.as_deref().is_none_or(bounded) && place.path.as_deref().is_none_or(bounded);
        let place = if place_fits {
            SavedPlace {
                change: place.change.min(MAX_SAVED_CHANGE),
                ..place
            }
        } else {
            SavedPlace::default()
        };
        Some(Self {
            subject,
            place,
            update: None,
            tab: None,
            since: None,
            commits: None,
        })
    }

    pub fn with_tab(mut self, tab: Option<&str>) -> Self {
        self.tab = tab.filter(|tab| bounded(tab)).map(str::to_owned);
        self
    }

    pub fn with_since(mut self, since: Option<SavedSince>) -> Self {
        self.since = since.filter(|since| bounded(&since.from));
        self
    }

    pub fn since(&self) -> Option<&SavedSince> {
        self.since.as_ref()
    }

    pub fn with_commits(mut self, commits: Option<SavedCommits>) -> Self {
        self.commits = commits.filter(|commits| {
            [&commits.base, &commits.oldest, &commits.newest]
                .into_iter()
                .all(|id| bounded(id))
        });
        self
    }

    pub fn commits(&self) -> Option<&SavedCommits> {
        self.commits.as_ref()
    }

    pub fn tab(&self) -> Option<&str> {
        self.tab.as_deref()
    }

    pub fn with_update(mut self, update: Option<SavedUpdate>) -> Self {
        self.update = update.and_then(SavedUpdate::bounded);
        self
    }

    pub fn update(&self) -> Option<&SavedUpdate> {
        self.update.as_ref()
    }

    pub fn subject(&self) -> &SavedSubject {
        &self.subject
    }

    pub fn place(&self) -> &SavedPlace {
        &self.place
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    #[serde(default)]
    recent_repositories: Vec<RepositoryField>,
    #[serde(default)]
    active: Option<WorktreeField>,
    #[serde(default)]
    layout: Option<LayoutField>,
    #[serde(default)]
    review: Option<ReviewField>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewField {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch: Option<BranchField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pull_request: Option<PullRequestField>,
    #[serde(default)]
    place: Option<PlaceField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    update: Option<UpdateField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tab: Option<String>,
    /// What is new since the last read. Optional, so the version stays: a
    /// build that does not know it refuses the file (`deny_unknown_fields`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<SinceField>,
    /// The commits the review is narrowed to. Optional, as `since` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commits: Option<CommitsField>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CommitsField {
    base: String,
    oldest: String,
    newest: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SinceField {
    from: String,
    #[serde(default)]
    commits: usize,
    #[serde(default)]
    rewritten: bool,
    #[serde(default)]
    shown: bool,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateField {
    from_base: String,
    from_head: String,
    #[serde(default)]
    changed: Vec<String>,
    #[serde(default)]
    left: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    covered_left: usize,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RevisionField {
    name: String,
    id: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BranchField {
    repository: String,
    target: RevisionField,
    feature: RevisionField,
    mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shape: Option<ShapeField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    facts: Option<FactsField>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ShapeField {
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oldest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reviewed_on: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FactsField {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    newest_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oldest_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    authors: Option<usize>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PullRequestField {
    provider: String,
    address: String,
    #[serde(default)]
    title: String,
    base: String,
    head: String,
    draft_source: String,
    draft_review: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PlaceField {
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    change: usize,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RepositoryField {
    repository: String,
    name: String,
    worktree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    closed_folders: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WorktreeField {
    repository: String,
    worktree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LayoutField {
    // Every field is optional so a file written before the sidebar existed, or
    // one that only remembers the sidebar, still reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_width_rem: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_width_rem: Option<f32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    sidebar_collapsed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    single_file: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    split: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hide_whitespace: bool,
    /// Older files hold the zoom, which is a setting now.
    #[serde(default, skip_serializing, rename = "zoom")]
    _zoom: serde::de::IgnoredAny,
}

impl Document {
    fn from_saved(saved: &SavedWorkspace) -> Self {
        let remote = saved.recents.iter().any(|entry| entry.host.is_some())
            || saved
                .active
                .as_ref()
                .is_some_and(|active| active.host.is_some());
        Self {
            version: if remote {
                STATE_VERSION
            } else {
                LOCAL_STATE_VERSION
            },
            recent_repositories: saved
                .recents
                .iter()
                .map(|entry| RepositoryField {
                    repository: entry.repository.clone(),
                    name: entry.name.clone(),
                    worktree: entry.worktree.to_string_lossy().into_owned(),
                    host: entry.host.clone(),
                    hidden_refs: entry.hidden_refs.iter().cloned().collect(),
                    hidden_prefixes: entry.hidden_prefixes.iter().cloned().collect(),
                    closed_folders: entry.closed_folders.iter().cloned().collect(),
                })
                .collect(),
            active: saved.active.as_ref().map(|active| WorktreeField {
                repository: active.repository.clone(),
                worktree: active.worktree.to_string_lossy().into_owned(),
                host: active.host.clone(),
            }),
            layout: (saved.history_width_rem.is_some()
                || saved.sidebar_width_rem.is_some()
                || saved.sidebar_collapsed
                || saved.single_file
                || saved.split
                || saved.hide_whitespace)
                .then_some(LayoutField {
                    history_width_rem: saved.history_width_rem,
                    sidebar_width_rem: saved.sidebar_width_rem,
                    sidebar_collapsed: saved.sidebar_collapsed,
                    single_file: saved.single_file,
                    split: saved.split,
                    hide_whitespace: saved.hide_whitespace,
                    _zoom: serde::de::IgnoredAny,
                }),
            review: saved.review.as_ref().map(ReviewField::of),
        }
    }

    fn into_saved(self) -> SavedWorkspace {
        let recents: Vec<SavedRepository> = self
            .recent_repositories
            .into_iter()
            .filter(|entry| {
                bounded(&entry.repository)
                    && bounded(&entry.name)
                    && usable_path(&entry.worktree)
                    && entry.host.as_deref().is_none_or(bounded)
            })
            .map(|entry| {
                let saved = SavedRepository::new(
                    entry.repository,
                    entry.name,
                    PathBuf::from(entry.worktree),
                )
                .with_hidden_refs(entry.hidden_refs)
                .with_hidden_prefixes(entry.hidden_prefixes)
                .with_closed_folders(entry.closed_folders);
                match entry.host {
                    Some(host) => saved.on_host(host),
                    None => saved,
                }
            })
            .take(MAX_RECENT_REPOSITORIES)
            .collect();
        let active = self
            .active
            .filter(|entry| {
                bounded(&entry.repository)
                    && usable_path(&entry.worktree)
                    && entry.host.as_deref().is_none_or(bounded)
            })
            .map(|entry| {
                let saved = SavedWorktree::new(entry.repository, PathBuf::from(entry.worktree));
                match entry.host {
                    Some(host) => saved.on_host(host),
                    None => saved,
                }
            });
        let layout = self.layout.unwrap_or_default();
        let review = self.review.and_then(ReviewField::into_review);
        SavedWorkspace {
            recents,
            active,
            history_width_rem: valid_width(layout.history_width_rem),
            sidebar_width_rem: valid_width(layout.sidebar_width_rem),
            sidebar_collapsed: layout.sidebar_collapsed,
            single_file: layout.single_file,
            split: layout.split,
            hide_whitespace: layout.hide_whitespace,
            review,
        }
    }
}

impl ReviewField {
    pub fn of(review: &SavedReview) -> Self {
        let revision = |revision: &SavedRevision| RevisionField {
            name: revision.name.clone(),
            id: revision.id.clone(),
        };
        let (branch, pull_request) = match &review.subject {
            SavedSubject::Branch(branch) => (
                Some(BranchField {
                    repository: branch.repository.clone(),
                    target: revision(&branch.target),
                    feature: revision(&branch.feature),
                    mode: branch.mode.token().to_owned(),
                    on: branch.on.clone(),
                    shape: branch.shape.as_ref().map(|shape| ShapeField {
                        kind: shape.preset.token().to_owned(),
                        oldest: shape.oldest.clone(),
                        reviewed_on: shape.reviewed_on.clone(),
                    }),
                    facts: branch.facts.as_ref().map(|facts| FactsField {
                        subject: facts.subject.clone(),
                        author: facts.author.clone(),
                        newest_seconds: facts.newest_seconds,
                        oldest_seconds: facts.oldest_seconds,
                        count: facts.count,
                        authors: facts.authors,
                    }),
                }),
                None,
            ),
            SavedSubject::PullRequest(pull) => (
                None,
                Some(PullRequestField {
                    provider: pull.provider.clone(),
                    address: pull.address.clone(),
                    title: pull.title.clone(),
                    base: pull.base.clone(),
                    head: pull.head.clone(),
                    draft_source: pull.draft_source.clone(),
                    draft_review: pull.draft_review.clone(),
                }),
            ),
        };
        Self {
            branch,
            pull_request,
            place: Some(PlaceField {
                file: review.place.file.clone(),
                path: review.place.path.clone(),
                change: review.place.change,
            }),
            update: review.update.as_ref().map(|update| UpdateField {
                from_base: update.from.0.clone(),
                from_head: update.from.1.clone(),
                changed: update.changed.clone(),
                left: update.left,
                covered_left: update.covered_left,
                notes: update.notes.clone(),
            }),
            tab: review.tab.clone(),
            since: review.since.as_ref().map(|since| SinceField {
                from: since.from.clone(),
                commits: since.commits,
                rewritten: since.rewritten,
                shown: since.shown,
            }),
            commits: review.commits.as_ref().map(|commits| CommitsField {
                base: commits.base.clone(),
                oldest: commits.oldest.clone(),
                newest: commits.newest.clone(),
            }),
        }
    }

    pub fn into_review(self) -> Option<SavedReview> {
        let subject = match (self.branch, self.pull_request) {
            (Some(branch), None) => {
                let mode = [
                    BranchComparisonMode::MergeBase,
                    BranchComparisonMode::TipToTip,
                ]
                .into_iter()
                .find(|mode| mode.token() == branch.mode)?;
                SavedSubject::Branch(SavedBranch {
                    repository: branch.repository,
                    target: SavedRevision::new(branch.target.name, branch.target.id),
                    feature: SavedRevision::new(branch.feature.name, branch.feature.id),
                    mode,
                    on: branch.on,
                    // A kind this build does not know is a review it names as
                    // two branches, not a review it cannot open.
                    shape: branch.shape.and_then(|shape| {
                        Some(ReviewShape {
                            preset: ReviewPreset::from_token(&shape.kind)?,
                            oldest: shape.oldest,
                            reviewed_on: shape.reviewed_on,
                        })
                    }),
                    facts: branch.facts.map(|facts| ReviewFacts {
                        subject: facts.subject,
                        author: facts.author,
                        newest_seconds: facts.newest_seconds,
                        oldest_seconds: facts.oldest_seconds,
                        count: facts.count,
                        authors: facts.authors,
                    }),
                })
            }
            (None, Some(pull)) => SavedSubject::PullRequest(SavedPullRequest {
                provider: pull.provider,
                address: pull.address,
                title: pull.title,
                base: pull.base,
                head: pull.head,
                draft_source: pull.draft_source,
                draft_review: pull.draft_review,
            }),
            _ => return None,
        };
        let place = self
            .place
            .map(|place| SavedPlace {
                file: place.file,
                path: place.path,
                change: place.change,
            })
            .unwrap_or_default();
        let update = self.update.map(|update| SavedUpdate {
            from: (update.from_base, update.from_head),
            changed: update.changed,
            left: update.left,
            covered_left: update.covered_left,
            notes: update.notes,
        });
        Some(
            SavedReview::new(subject, place)?
                .with_update(update)
                .with_tab(self.tab.as_deref())
                .with_since(self.since.map(|since| SavedSince {
                    from: since.from,
                    commits: since.commits,
                    rewritten: since.rewritten,
                    shown: since.shown,
                }))
                .with_commits(self.commits.map(|commits| SavedCommits {
                    base: commits.base,
                    oldest: commits.oldest,
                    newest: commits.newest,
                })),
        )
    }
}

/// Only making it absolute is right, and deliberately not "cleaning" it:
/// `..` is a file-system operation, not text editing. In `root/alias/../project`
/// where `alias` is a symbolic link, the kernel follows the link and then steps
/// out of the link's target, which can be a different directory than
/// `root/project`.
///
/// A path that starts at the root is kept as well. On Unix that is every
/// absolute path; on Windows it is how a checkout on a remote host is named,
/// and making it absolute would put a drive before it.
fn absolute_checkout(path: PathBuf) -> PathBuf {
    if path.is_absolute() || path.has_root() {
        return path;
    }
    std::path::absolute(&path).unwrap_or(path)
}

fn short_enough(value: &str) -> bool {
    value.len() <= MAX_STATE_TEXT
}

fn bounded(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_STATE_TEXT
}

fn usable_path(value: &str) -> bool {
    let path = Path::new(value);
    bounded(value) && !value.contains('\0') && (path.is_absolute() || path.has_root())
}

fn valid_width(width: Option<f32>) -> Option<f32> {
    width.filter(|width| {
        width.is_finite()
            && (MIN_SANE_HISTORY_WIDTH_REM..=MAX_SANE_HISTORY_WIDTH_REM).contains(width)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn saved() -> SavedWorkspace {
        SavedWorkspace::new(
            vec![
                SavedRepository::new("/work/project/.git", "project", "/work/project"),
                SavedRepository::new("/work/other/.git", "other", "/work/other"),
            ],
            Some(SavedWorktree::new(
                "/work/project/.git",
                "/work/project-review",
            )),
            Some(31.5),
        )
    }

    #[test]
    fn a_saved_workspace_round_trips_through_its_file() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        store.save(&saved()).expect("the state is written");
        assert_eq!(store.load(), saved());
    }

    #[test]
    fn an_oversized_file_is_refused_without_parsing_it() {
        let directory = TempDir::new().expect("a temporary directory");
        let path = directory.path().join("workspace.json");
        let mut document = String::from("{\"version\":1,\"padding\":\"");
        document.push_str(&"a".repeat(MAX_STATE_BYTES));
        document.push_str("\"}");
        std::fs::write(&path, document).expect("a large file");
        assert_eq!(
            WorkspaceStore::at(&path).load(),
            SavedWorkspace::default(),
            "a file past the bound is not a document"
        );
    }

    #[test]
    fn malformed_and_newer_documents_read_as_nothing() {
        let directory = TempDir::new().expect("a temporary directory");
        let path = directory.path().join("workspace.json");
        std::fs::write(&path, "{ not json").expect("a malformed file");
        assert_eq!(WorkspaceStore::at(&path).load(), SavedWorkspace::default());
        std::fs::write(
            &path,
            "{\"version\":4,\"layout\":{\"history_width_rem\":22}}",
        )
        .expect("a newer file");
        assert_eq!(WorkspaceStore::at(&path).load(), SavedWorkspace::default());
        std::fs::write(
            &path,
            "{\"version\":1,\"layout\":{\"history_width_rem\":-4}}",
        )
        .expect("an implausible width");
        assert_eq!(
            WorkspaceStore::at(&path).load().history_width_rem(),
            None,
            "an impossible width is dropped, the rest of the document is kept"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_checkout_is_remembered_absolute_without_rewriting_its_dot_dot() {
        let cwd = std::env::current_dir().expect("a working directory");
        let relative = PathBuf::from("..").join("sibling");
        let saved = SavedWorkspace::new(
            vec![SavedRepository::new(
                "/work/project/.git",
                "project",
                &relative,
            )],
            Some(SavedWorktree::new("/work/project/.git", &relative)),
            None,
        );
        let expected = cwd.join("..").join("sibling");
        assert_eq!(saved.recents()[0].worktree(), expected);
        assert_eq!(saved.active_worktree(), Some(expected.as_path()));

        assert_eq!(
            absolute_checkout(PathBuf::from("/work/alias/../project")),
            PathBuf::from("/work/alias/../project")
        );
        assert_eq!(
            absolute_checkout(PathBuf::from("/../project")),
            PathBuf::from("/../project")
        );
        assert_eq!(
            absolute_checkout(PathBuf::from("/work/./project")),
            PathBuf::from("/work/project")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_checkout_whose_path_is_not_utf8_is_not_remembered() {
        use std::os::unix::ffi::OsStrExt as _;

        let unreadable = PathBuf::from(std::ffi::OsStr::from_bytes(b"/work/\xff/project"));
        let saved = SavedWorkspace::new(
            vec![SavedRepository::new(
                "/work/project/.git",
                "project",
                unreadable.clone(),
            )],
            Some(SavedWorktree::new("/work/project/.git", unreadable)),
            None,
        );
        assert!(saved.recents().is_empty());
        assert_eq!(saved.active_worktree(), None);
    }

    #[test]
    fn a_failed_write_keeps_the_state_that_was_already_saved() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        store.save(&saved()).expect("the first state is written");
        let unwritable = WorkspaceStore::at(directory.path().join("workspace.json/inside.json"));
        assert!(
            unwritable
                .save(&SavedWorkspace::new(Vec::new(), None, None))
                .is_err(),
            "a path below a file cannot be written"
        );
        assert_eq!(store.load(), saved(), "the earlier state is still there");
    }

    fn branch_review() -> SavedReview {
        SavedReview::new(
            SavedSubject::Branch(SavedBranch {
                repository: "/work/project/.git".to_owned(),
                target: SavedRevision::new("main", "a".repeat(40)),
                feature: SavedRevision::new("topic", "b".repeat(40)),
                mode: BranchComparisonMode::TipToTip,
                on: None,
                shape: None,
                facts: None,
            }),
            SavedPlace {
                file: Some("git/file/src/lib.rs".to_owned()),
                path: Some("src/lib.rs".to_owned()),
                change: 3,
            },
        )
        .expect("a review that fits")
    }

    fn pull_request_review() -> SavedReview {
        SavedReview::new(
            SavedSubject::PullRequest(SavedPullRequest {
                provider: "github".to_owned(),
                address: "https://github.com/octo/proofread/pull/12".to_owned(),
                title: "Add the pull request reader".to_owned(),
                base: "c".repeat(40),
                head: "d".repeat(40),
                draft_source: "github/octo/proofread".to_owned(),
                draft_review: "octo/proofread#12".to_owned(),
            }),
            SavedPlace::default(),
        )
        .expect("a review that fits")
    }

    #[test]
    fn the_review_being_read_round_trips_through_its_file() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        for review in [branch_review(), pull_request_review()] {
            let state = saved().with_review(Some(review));
            store.save(&state).expect("the state is written");
            assert_eq!(store.load(), state);
        }
    }

    #[test]
    fn hidden_refs_stay_with_their_repository_and_a_file_without_them_loads() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        let hidden: BTreeSet<String> = ["refs/heads/topic", "refs/remotes/origin/old"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let state = SavedWorkspace::new(
            vec![
                SavedRepository::new("/work/project/.git", "project", "/work/project")
                    .with_hidden_refs(hidden.clone())
                    .with_hidden_prefixes(["refs/remotes/".to_owned()])
                    .with_closed_folders(["refs/heads/claude/".to_owned()]),
                SavedRepository::new("/work/other/.git", "other", "/work/other"),
            ],
            None,
            None,
        );
        store.save(&state).expect("the state is written");
        let loaded = store.load();
        assert_eq!(loaded, state);
        assert_eq!(loaded.recents()[0].hidden_refs(), &hidden);
        assert!(
            loaded.recents()[0]
                .hidden_prefixes()
                .contains("refs/remotes/")
        );
        assert!(
            loaded.recents()[0]
                .closed_folders()
                .contains("refs/heads/claude/")
        );
        assert!(loaded.recents()[1].closed_folders().is_empty());
        assert!(loaded.recents()[1].hidden_prefixes().is_empty());
        assert!(loaded.recents()[1].hidden_refs().is_empty());

        store.save(&saved()).expect("saved");
        let text = std::fs::read_to_string(store.path()).expect("the file");
        assert!(!text.contains("hidden_refs"), "{text}");
        assert!(!text.contains("hidden_prefixes"), "{text}");
        assert!(!text.contains("closed_folders"), "{text}");
        std::fs::write(
            store.path(),
            "{\"version\":1,\"recent_repositories\":[{\"repository\":\"/r/.git\",\"name\":\"r\",\"worktree\":\"/r\"}]}",
        )
        .expect("an older file");
        assert_eq!(store.load().recents().len(), 1, "an older file still loads");
    }

    #[test]
    fn eyes_too_large_for_the_file_are_forgotten_from_the_least_recent_first() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        let long = "x".repeat(200);
        let recents: Vec<SavedRepository> = (0..MAX_RECENT_REPOSITORIES)
            .map(|index| {
                SavedRepository::new(
                    format!("/work/r{index}/.git"),
                    format!("r{index}"),
                    format!("/work/r{index}"),
                )
                .with_hidden_refs(
                    (0..MAX_HIDDEN_REFS).map(|name| format!("refs/heads/{long}/{name}")),
                )
                .with_closed_folders(
                    (0..MAX_CLOSED_FOLDERS).map(|name| format!("refs/heads/{long}/{name}/")),
                )
            })
            .collect();
        let state = SavedWorkspace::new(recents, None, None);
        store.save(&state).expect("the state is written");
        let loaded = store.load();
        assert_eq!(loaded.recents().len(), MAX_RECENT_REPOSITORIES);
        assert_eq!(
            loaded.recents()[0].hidden_refs().len(),
            MAX_HIDDEN_REFS,
            "the most recent repository keeps its eyes"
        );
        assert_eq!(
            loaded.recents()[0].closed_folders().len(),
            MAX_CLOSED_FOLDERS
        );
        let last = &loaded.recents()[MAX_RECENT_REPOSITORIES - 1];
        assert!(
            last.hidden_refs().is_empty() && last.closed_folders().is_empty(),
            "the least recent forgets them"
        );
    }

    #[test]
    fn the_branch_a_commit_was_chosen_on_is_kept_and_a_file_without_it_loads() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        let SavedSubject::Branch(branch) = branch_review().subject else {
            unreachable!("a branch review");
        };
        let on = |name: Option<&str>| {
            SavedReview::new(
                SavedSubject::Branch(SavedBranch {
                    on: name.map(str::to_owned),
                    ..branch.clone()
                }),
                SavedPlace::default(),
            )
            .expect("a review that fits")
        };
        let state = saved().with_review(Some(on(Some("agent/foo"))));
        store.save(&state).expect("the state is written");
        assert_eq!(store.load(), state);
        let loaded = store.load();
        let Some(SavedSubject::Branch(kept)) = loaded.review().map(SavedReview::subject) else {
            panic!("a branch review");
        };
        assert_eq!(kept.on.as_deref(), Some("agent/foo"));

        store
            .save(&saved().with_review(Some(on(None))))
            .expect("saved");
        let text = std::fs::read_to_string(store.path()).expect("the file");
        assert!(!text.contains("\"on\""), "{text}");
        assert_eq!(store.load().review(), Some(&on(None)));
    }

    #[test]
    fn the_shape_and_facts_of_a_review_are_kept() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        let SavedSubject::Branch(branch) = branch_review().subject else {
            unreachable!("a branch review");
        };
        let with = |shape: Option<ReviewShape>, facts: Option<ReviewFacts>| {
            SavedReview::new(
                SavedSubject::Branch(SavedBranch {
                    shape,
                    facts,
                    ..branch.clone()
                }),
                SavedPlace::default(),
            )
            .expect("a review that fits")
        };
        let shape = ReviewShape {
            preset: ReviewPreset::Range,
            oldest: Some("c".repeat(40)),
            reviewed_on: Some("9 Dec".to_owned()),
        };
        let facts = ReviewFacts {
            subject: Some("feat: add parser".to_owned()),
            author: Some("Claude".to_owned()),
            newest_seconds: Some(200),
            oldest_seconds: Some(100),
            count: Some(3),
            authors: Some(1),
        };
        let kept = with(Some(shape), Some(facts));
        store
            .save(&saved().with_review(Some(kept.clone())))
            .expect("saved");
        assert_eq!(store.load().review(), Some(&kept));

        store
            .save(&saved().with_review(Some(with(None, None))))
            .expect("saved");
        let text = std::fs::read_to_string(store.path()).expect("the file");
        assert!(!text.contains("shape") && !text.contains("facts"), "{text}");

        let text = std::fs::read_to_string(store.path()).expect("the file");
        let future = text.replacen(
            "\"mode\"",
            "\"shape\": {\"kind\": \"not-yet\"}, \"mode\"",
            1,
        );
        assert_ne!(text, future);
        std::fs::write(store.path(), future).expect("written");
        assert_eq!(store.load().review(), Some(&with(None, None)));
    }

    #[test]
    fn what_the_last_update_did_is_kept_with_the_review() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        let update = SavedUpdate {
            from: ("1111".to_owned(), "2222".to_owned()),
            changed: vec!["src/a.rs".to_owned(), "b.txt".to_owned()],
            left: 1,
            covered_left: 1,
            notes: vec![
                "src/a.rs changed in this update, so you are at the top of the file.".to_owned(),
            ],
        };
        for review in [branch_review(), pull_request_review()] {
            let state = saved().with_review(Some(review.with_update(Some(update.clone()))));
            store.save(&state).expect("the state is written");
            let loaded = store.load();
            assert_eq!(loaded, state);
            assert_eq!(loaded.review().and_then(SavedReview::update), Some(&update));
        }
        store
            .save(&saved().with_review(Some(branch_review())))
            .expect("saved");
        let text = std::fs::read_to_string(store.path()).expect("the file");
        assert!(!text.contains("\"update\""), "{text}");
    }

    #[test]
    fn the_sidebar_is_remembered_and_a_file_without_one_loads() {
        let directory = TempDir::new().expect("a temporary directory");
        let path = directory.path().join("workspace.json");
        let store = WorkspaceStore::at(&path);
        store
            .save(&SavedWorkspace::default().with_sidebar(Some(18.), true))
            .expect("a write");
        let loaded = store.load();
        assert_eq!(loaded.sidebar_width_rem(), Some(18.));
        assert!(loaded.sidebar_collapsed());
        assert_eq!(loaded.history_width_rem(), None);

        std::fs::write(
            &path,
            "{\"version\":2,\"layout\":{\"history_width_rem\":30}}",
        )
        .expect("a file from before the sidebar");
        let loaded = store.load();
        assert_eq!(loaded.history_width_rem(), Some(30.));
        assert_eq!(loaded.sidebar_width_rem(), None);
        assert!(!loaded.sidebar_collapsed());
    }

    #[test]
    fn how_the_reviewer_reads_is_remembered_and_defaults_to_one_scroll_unified() {
        let directory = TempDir::new().expect("a temporary directory");
        let path = directory.path().join("workspace.json");
        let store = WorkspaceStore::at(&path);
        store
            .save(&SavedWorkspace::default().with_reading(true, true))
            .expect("a write");
        let loaded = store.load();
        assert!(loaded.single_file() && loaded.split());
        store
            .save(&SavedWorkspace::default().with_reading(false, true))
            .expect("a write");
        let loaded = store.load();
        assert!(!loaded.single_file() && loaded.split() && !loaded.whitespace_hidden());
        store
            .save(&SavedWorkspace::default().with_whitespace_hidden(true))
            .expect("a write");
        let loaded = store.load();
        assert!(!loaded.split() && loaded.whitespace_hidden());

        std::fs::write(
            &path,
            "{\"version\":2,\"layout\":{\"history_width_rem\":30}}",
        )
        .expect("a file from before the choices");
        let loaded = store.load();
        assert!(!loaded.single_file() && !loaded.split() && !loaded.whitespace_hidden());
    }

    #[test]
    fn an_older_file_loads_and_an_unusable_review_costs_only_the_review() {
        let directory = TempDir::new().expect("a temporary directory");
        let path = directory.path().join("workspace.json");
        std::fs::write(
            &path,
            "{\"version\":1,\"active\":{\"repository\":\"/w/.git\",\"worktree\":\"/w\"},\
             \"layout\":{\"history_width_rem\":30}}",
        )
        .expect("a version 1 file");
        let loaded = WorkspaceStore::at(&path).load();
        assert_eq!(loaded.active_worktree(), Some(Path::new("/w")));
        assert_eq!(loaded.history_width_rem(), Some(30.));
        assert_eq!(loaded.review(), None);

        let both = |branch: &str, pull: &str| {
            format!(
                "{{\"version\":2,\"layout\":{{\"history_width_rem\":30}},\"review\":{{{branch}{pull}}}}}"
            )
        };
        let branch = "\"branch\":{\"repository\":\"r\",\"target\":{\"name\":\"main\",\"id\":\"1\"},\
                      \"feature\":{\"name\":\"t\",\"id\":\"2\"},\"mode\":\"tip-to-tip\"}";
        let pull = ",\"pull_request\":{\"provider\":\"g\",\"address\":\"u\",\"base\":\"1\",\
                     \"head\":\"2\",\"draft_source\":\"s\",\"draft_review\":\"r\"}";
        let unusable = [
            both(branch, pull),
            both(&branch.replace("tip-to-tip", "sideways"), ""),
            both("", ""),
            both(&branch.replace("\"id\":\"1\"", "\"id\":\"\""), ""),
        ];
        for document in unusable {
            std::fs::write(&path, &document).expect("a file");
            let loaded = WorkspaceStore::at(&path).load();
            assert_eq!(loaded.review(), None, "no review in {document}");
            assert_eq!(
                loaded.history_width_rem(),
                Some(30.),
                "the rest of the state survives {document}"
            );
        }
        std::fs::write(&path, both(branch, "")).expect("a usable file");
        assert!(WorkspaceStore::at(&path).load().review().is_some());
    }

    #[test]
    fn a_file_that_still_holds_the_zoom_loads_and_is_written_without_it() {
        let directory = TempDir::new().expect("a temporary directory");
        let path = directory.path().join("workspace.json");
        std::fs::write(
            &path,
            "{\"version\":2,\"layout\":{\"history_width_rem\":30,\"zoom\":125}}",
        )
        .expect("an older file");
        let store = WorkspaceStore::at(&path);
        let loaded = store.load();
        assert_eq!(loaded.history_width_rem(), Some(30.));
        store.save(&loaded).expect("save it again");
        let written = std::fs::read_to_string(&path).expect("the file");
        assert!(
            written.contains("history_width_rem") && !written.contains("zoom"),
            "{written}"
        );
    }

    #[test]
    fn a_review_too_large_to_read_back_is_not_remembered() {
        let huge = "x".repeat(MAX_STATE_TEXT + 1);
        let subject = SavedSubject::Branch(SavedBranch {
            repository: huge,
            target: SavedRevision::new("main", "1"),
            feature: SavedRevision::new("topic", "2"),
            mode: BranchComparisonMode::MergeBase,
            on: None,
            shape: None,
            facts: None,
        });
        assert_eq!(SavedReview::new(subject, SavedPlace::default()), None);
        let place = SavedPlace {
            file: Some("y".repeat(MAX_STATE_TEXT + 1)),
            path: None,
            change: usize::MAX,
        };
        let kept = SavedReview::new(branch_review().subject, place).expect("the review fits");
        assert_eq!(kept.place(), &SavedPlace::default());
    }

    #[test]
    fn a_repository_on_another_host_is_saved_with_its_host_as_version_three() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        let remote = SavedWorkspace::new(
            vec![
                SavedRepository::new("ssh://dev/srv/app/.git", "app", "/srv/app")
                    .on_host("dev")
                    .with_hidden_refs(["refs/heads/topic".to_owned()])
                    .with_closed_folders(["refs/heads/feature/".to_owned()]),
                SavedRepository::new("/work/project/.git", "project", "/work/project"),
                SavedRepository::new("ssh://stage/srv/app/.git", "app", "/srv/app")
                    .on_host("stage"),
            ],
            Some(SavedWorktree::new("ssh://dev/srv/app/.git", "/srv/app").on_host("dev")),
            None,
        );
        store.save(&remote).expect("save");
        let text = std::fs::read_to_string(store.path()).expect("the file");
        assert!(text.contains("\"version\": 3"), "{text}");
        let loaded = store.load();
        assert_eq!(loaded, remote);
        assert_eq!(loaded.active_host(), Some("dev"));
        assert_eq!(loaded.recents()[1].host(), None, "the local entry has none");
        let stage = &loaded.recents()[2];
        assert_eq!(stage.host(), Some("stage"));
        assert!(
            stage.hidden_refs().is_empty() && stage.closed_folders().is_empty(),
            "two hosts with the same checkout path do not share sidebar state"
        );

        store.save(&saved()).expect("save");
        let text = std::fs::read_to_string(store.path()).expect("the file");
        assert!(text.contains("\"version\": 2"), "{text}");
        assert!(
            !text.contains("host"),
            "a local document is unchanged: {text}"
        );
    }
}
