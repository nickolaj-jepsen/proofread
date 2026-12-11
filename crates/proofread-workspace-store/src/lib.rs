//! The workspace document kept between runs, and the headless store for it.
//!
//! What a restart may bring back is deliberately narrow: the repositories the
//! reviewer visited, the worktree they were last in, the width they gave the
//! history pane, and the one review they were reading — which comparison, at
//! which pinned revisions, in which mode, and the file and change they were on.
//! No selected commit, parent, tool, plugin approval, comment, or checkout
//! request is written, because those belong to the session that produced them
//! and to owners that outlive a restart only by being read again. The findings
//! of a review are not here either: they live in the review's own draft file
//! (`proofread-review-store`), which this record only points at.
//!
//! The file lives in the standard per-user state directory, outside every
//! repository, and is written atomically: a torn write can lose the latest
//! change but never the state already on disk. Reading is bounded and tolerant
//! by design — a missing, unreadable, oversized, malformed, or newer-versioned
//! file means "nothing saved", never a failed start.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use proofread_atomic_file::{read_bounded, replace_atomically};
use proofread_comparison::{BranchComparisonMode, ReviewFacts, ReviewPreset, ReviewShape};
use serde::{Deserialize, Serialize};

/// The newest document version this build reads.
///
/// Version 3 is the same document with a host on the repositories that are on
/// another machine. A document that names none is written as version 2, so a
/// workspace that never left this machine is the file earlier builds wrote.
const STATE_VERSION: u32 = 3;

/// The version a document with no repository on another host is written as.
const LOCAL_STATE_VERSION: u32 = 2;

/// The oldest document version this build still reads. Version 1 is the same
/// document without a review.
const OLDEST_STATE_VERSION: u32 = 1;

/// The furthest change index kept: a position beyond any real file is noise.
const MAX_SAVED_CHANGE: usize = 1_000_000;

/// The most bytes this owner will read or write.
///
/// The field bounds below keep each field small, and [`WorkspaceStore::save`]
/// forgets the least recent repositories' eyes and folders when all of them
/// together would not fit, so everything this build writes can be read back;
/// the cap exists so a corrupted or hostile file is refused before it is
/// parsed.
const MAX_STATE_BYTES: usize = 256 * 1024;

/// The longest path, repository identity, or name kept.
const MAX_STATE_TEXT: usize = 4096;

/// How many visited repositories are kept, most recent first.
///
/// It matches the in-memory navigation list: a picker that remembers more than
/// the workspace can show would have entries nothing ever selects.
const MAX_RECENT_REPOSITORIES: usize = 8;

/// How many hidden refs one repository keeps. The rest are shown again after a
/// restart rather than letting one repository's refs outgrow the file's bound.
const MAX_HIDDEN_REFS: usize = 256;

/// How many hidden prefixes (a whole group of refs each) one repository keeps.
const MAX_HIDDEN_PREFIXES: usize = 64;

/// How many closed sidebar folders one repository keeps.
const MAX_CLOSED_FOLDERS: usize = 64;

/// The narrowest saved width, in rems, worth restoring.
const MIN_SANE_HISTORY_WIDTH_REM: f32 = 1.;

/// The widest saved width, in rems, worth restoring.
///
/// A saved width larger than any plausible window is a corrupt document, not a
/// layout choice; the window clamp decides the real value from here.
const MAX_SANE_HISTORY_WIDTH_REM: f32 = 200.;

/// Where the application keeps its own state between runs.
///
/// The path is supplied by the composition: the desktop bootstrap resolves the
/// standard per-user location (`$XDG_STATE_HOME/proofread/workspace.json` on
/// Linux), and a test root supplies its own temporary one.
/// A store is a plain location, not a configuration format, and this owner
/// writes only that one file: it reads no repository through it and discovers no
/// other path. It also does not police the location — a host that named a
/// directory inside a repository would get exactly that — so the trustworthy
/// location is the resolved standard one or one the host chose deliberately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceStore {
    path: PathBuf,
}

impl WorkspaceStore {
    /// Use an explicit state file.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The state file this store reads and replaces.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read the saved workspace, or nothing if it cannot be trusted.
    ///
    /// Every failure — no file, no permission, too many bytes, invalid UTF-8,
    /// malformed or newer JSON — is the same answer: this start begins without
    /// saved state. Nothing is repaired or overwritten here; the next committed
    /// context replaces the file through the ordinary write path.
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

    /// Replace the saved workspace with `saved`.
    ///
    /// The document is written to a sibling file and renamed over the old one,
    /// so an interrupted write leaves the previous state intact. Callers run
    /// this off the UI thread and treat an error as "this change was not
    /// remembered"; nothing in the session depends on it.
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

/// What a restart may bring back, in the order it is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedWorkspace {
    recents: Vec<SavedRepository>,
    active: Option<SavedWorktree>,
    history_width_rem: Option<f32>,
    /// The sidebar's width and whether the reviewer collapsed it: per reviewer,
    /// across reviews.
    sidebar_width_rem: Option<f32>,
    sidebar_collapsed: bool,
    /// How the reviewer reads a diff, across reviews: one file at a time
    /// instead of every file in one scroll, and side by side instead of unified.
    single_file: bool,
    split: bool,
    review: Option<SavedReview>,
}

impl SavedWorkspace {
    pub fn new(
        recents: Vec<SavedRepository>,
        active: Option<SavedWorktree>,
        history_width_rem: Option<f32>,
    ) -> Self {
        // A recent entry is a repository, not a checkout: visiting a second
        // worktree of one repository moves that repository up rather than
        // listing the same history twice.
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
            review: None,
        }
    }

    /// The same state remembering how the reviewer reads a diff.
    pub fn with_reading(mut self, single_file: bool, split: bool) -> Self {
        self.single_file = single_file;
        self.split = split;
        self
    }

    /// Whether the reviewer chose one file at a time.
    pub fn single_file(&self) -> bool {
        self.single_file
    }

    /// Whether the reviewer chose a split diff.
    pub fn split(&self) -> bool {
        self.split
    }

    /// The same state remembering the repository sidebar's width and whether it
    /// is collapsed.
    pub fn with_sidebar(mut self, width_rem: Option<f32>, collapsed: bool) -> Self {
        self.sidebar_width_rem = width_rem
            .filter(|width| width.is_finite())
            .map(|width| width.clamp(MIN_SANE_HISTORY_WIDTH_REM, MAX_SANE_HISTORY_WIDTH_REM));
        self.sidebar_collapsed = collapsed;
        self
    }

    /// The sidebar width the reviewer last chose, in rems.
    pub fn sidebar_width_rem(&self) -> Option<f32> {
        self.sidebar_width_rem
    }

    /// Whether the reviewer left the sidebar collapsed.
    pub fn sidebar_collapsed(&self) -> bool {
        self.sidebar_collapsed
    }

    /// The same state remembering the review that was being read.
    pub fn with_review(mut self, review: Option<SavedReview>) -> Self {
        self.review = review;
        self
    }

    /// The review the last run was reading, when it was reading one.
    pub fn review(&self) -> Option<&SavedReview> {
        self.review.as_ref()
    }

    /// Visited repositories, most recent first.
    pub fn recents(&self) -> &[SavedRepository] {
        &self.recents
    }

    /// The checkout the last run was in, when it had one open.
    ///
    /// Visiting a repository without being in one — a dragged divider, a picker
    /// entry that was never opened — does not reopen anything on the next start.
    pub fn active_worktree(&self) -> Option<&Path> {
        self.active.as_ref().map(|active| active.worktree())
    }

    /// The host the active checkout is on, when it is not this machine.
    pub fn active_host(&self) -> Option<&str> {
        self.active.as_ref().and_then(SavedWorktree::host)
    }

    /// The repository identity the active checkout belonged to.
    pub fn active_repository(&self) -> Option<&str> {
        self.active.as_ref().map(SavedWorktree::repository)
    }

    /// The history width the reviewer last chose, in rems.
    pub fn history_width_rem(&self) -> Option<f32> {
        self.history_width_rem
    }
}

/// One visited repository: the shared identity, its name, the checkout the
/// reviewer was last in, and the refs hidden from its sidebar's graph.
///
/// What the sidebar remembers lives here, on the recents entry, so it is kept
/// exactly as long as the repository is: a repository that falls off the
/// recents list forgets its eyes with it.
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

    /// The host the checkout is on, when it is not this machine.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// The same repository with these sidebar folders (`refs/heads/claude/`)
    /// closed. Folders past the bound are not remembered.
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

    /// The same repository with these refs, by full name, hidden from its
    /// graph. Names past the bound are not remembered.
    pub fn with_hidden_refs(mut self, hidden: impl IntoIterator<Item = String>) -> Self {
        self.hidden_refs = hidden
            .into_iter()
            .filter(|name| bounded(name))
            .take(MAX_HIDDEN_REFS)
            .collect();
        self
    }

    /// The same repository with every ref under these prefixes (`refs/remotes/`,
    /// `refs/heads/claude/`) hidden from its graph, now and when created later.
    /// Prefixes past the bound are not remembered.
    pub fn with_hidden_prefixes(mut self, prefixes: impl IntoIterator<Item = String>) -> Self {
        self.hidden_prefixes = prefixes
            .into_iter()
            .filter(|prefix| bounded(prefix))
            .take(MAX_HIDDEN_PREFIXES)
            .collect();
        self
    }

    /// The prefixes that hide every ref under them.
    pub fn hidden_prefixes(&self) -> &BTreeSet<String> {
        &self.hidden_prefixes
    }

    /// The refs hidden from this repository's graph, by full name.
    pub fn hidden_refs(&self) -> &BTreeSet<String> {
        &self.hidden_refs
    }

    /// The canonical shared-repository identity.
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// The repository's own name, shared by every checkout.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The checkout to open to return to this repository.
    pub fn worktree(&self) -> &Path {
        &self.worktree
    }
}

/// The checkout a restart reopens.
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

    /// The same checkout as it is on the host `alias`.
    #[must_use]
    pub fn on_host(mut self, alias: impl Into<String>) -> Self {
        self.host = Some(alias.into());
        self
    }

    /// The host the checkout is on, when it is not this machine.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// The canonical shared-repository identity the checkout belongs to.
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// The checkout path, read again on restart rather than trusted.
    pub fn worktree(&self) -> &Path {
        &self.worktree
    }
}

/// One revision a review is pinned to: the name the reviewer knew it by and
/// the full identity it meant.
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

/// A local branch comparison: both sides pinned, and how they are compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedBranch {
    /// The shared identity of the repository the comparison was read from.
    pub repository: String,
    pub target: SavedRevision,
    pub feature: SavedRevision,
    pub mode: BranchComparisonMode,
    /// The branch a commit or a range of commits was chosen on, which names
    /// the review ("a1b2c3d on agent/foo"). Absent for a review of two named
    /// branches, and for a commit that was chosen on no branch.
    pub on: Option<String>,
    /// How the review was started (its preset, a range's oldest commit), which
    /// decides its name. Absent for a review of two named branches.
    pub shape: Option<ReviewShape>,
    /// What its commits are, taken when they were read, for the line under the
    /// name. Absent until they have been read.
    pub facts: Option<ReviewFacts>,
}

/// A pull request opened by its address, at the revisions that were read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedPullRequest {
    pub provider: String,
    /// The address the reviewer opened, which is what opens it again.
    pub address: String,
    pub title: String,
    pub base: String,
    pub head: String,
    /// The identity of the review's private draft, so the findings can be
    /// reached even when the pull request itself cannot be fetched.
    pub draft_source: String,
    pub draft_review: String,
}

/// What a review is: the thing a restart opens again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedSubject {
    Branch(SavedBranch),
    PullRequest(SavedPullRequest),
}

/// Where in the review the reviewer was reading.
///
/// It is stated in terms of the comparison rather than of the screen: the file
/// by its stable identity (and the path it showed, for a file whose identity
/// changed), and the ordinal of the change in that file. Both mean the same
/// place at any window size or zoom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedPlace {
    pub file: Option<String>,
    pub path: Option<String>,
    pub change: usize,
}

/// What the last update of the review did, so a restart shows the same
/// markers and notes the update left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedUpdate {
    /// The pinned base and head before the update.
    pub from: (String, String),
    /// The paths whose change differed from before, or were new.
    pub changed: Vec<String>,
    /// How many files of the earlier review left it.
    pub left: usize,
    /// How many of those had been covered by a mark.
    pub covered_left: usize,
    /// What the update did to the reading position, in words.
    pub notes: Vec<String>,
}

/// A branch review narrowed to what is new since the reviewer last read it:
/// the head that was read, and whether the narrower comparison is the one shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSince {
    /// The full id of the head the reviewer last read.
    pub from: String,
    /// How many commits the branch gained since.
    pub commits: usize,
    /// Whether that head is no longer part of the branch, so the two are
    /// compared tip to tip.
    pub rewritten: bool,
    /// Whether the review shows only what is new.
    pub shown: bool,
}

/// The most changed paths, and the longest path or note, one update keeps.
const MAX_UPDATE_PATHS: usize = 50;
const MAX_UPDATE_TEXT: usize = 512;
const MAX_UPDATE_NOTES: usize = 4;

impl SavedUpdate {
    /// The update as the file can hold it: what does not fit is left out, never
    /// cut.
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

/// The review that was being read, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedReview {
    subject: SavedSubject,
    place: SavedPlace,
    update: Option<SavedUpdate>,
    /// The token of the list column's open tab.
    tab: Option<String>,
    /// What is new since the last read, for a branch review that offers it.
    since: Option<SavedSince>,
}

impl SavedReview {
    /// A review to remember, or nothing when a field is too large to write
    /// back: the file must always be readable by the build that wrote it.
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
        // A place that cannot be kept loses only itself: the review reopens at
        // its first file.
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
        })
    }

    /// The same review with the tab of the list column that is open.
    pub fn with_tab(mut self, tab: Option<&str>) -> Self {
        self.tab = tab.filter(|tab| bounded(tab)).map(str::to_owned);
        self
    }

    /// The same review narrowed, or offering to narrow, to what is new.
    pub fn with_since(mut self, since: Option<SavedSince>) -> Self {
        self.since = since.filter(|since| bounded(&since.from));
        self
    }

    /// What is new since the last read, when the review offers it.
    pub fn since(&self) -> Option<&SavedSince> {
        self.since.as_ref()
    }

    /// The token of the tab that was open, when one was kept.
    pub fn tab(&self) -> Option<&str> {
        self.tab.as_deref()
    }

    /// The same review with what its last update did.
    pub fn with_update(mut self, update: Option<SavedUpdate>) -> Self {
        self.update = update.and_then(SavedUpdate::bounded);
        self
    }

    /// What the review's last update did, when it left markers.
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

/// The on-disk shape. It is a private wire format; `SavedWorkspace` is the
/// model the rest of the application uses.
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
    /// What the last update did. Absent in a state no update has touched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    update: Option<UpdateField>,
    /// The tab of the list column that was open. A name this build does not
    /// know opens the first tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tab: Option<String>,
    /// What is new since the last read. Optional, so the version stays: a
    /// build that does not know it refuses the file (`deny_unknown_fields`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<SinceField>,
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
    /// Full ref names hidden from the sidebar's graph. Absent means none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden_refs: Vec<String>,
    /// Ref prefixes whose every ref is hidden. Absent means none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden_prefixes: Vec<String>,
    /// Sidebar folders (ref prefixes) the reviewer closed. Absent means none.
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

#[derive(Debug, Deserialize, Serialize)]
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
    /// Absent means the defaults: every file in one scroll, unified.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    single_file: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    split: bool,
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
                || saved.split)
                .then_some(LayoutField {
                    history_width_rem: saved.history_width_rem,
                    sidebar_width_rem: saved.sidebar_width_rem,
                    sidebar_collapsed: saved.sidebar_collapsed,
                    single_file: saved.single_file,
                    split: saved.split,
                }),
            review: saved.review.as_ref().map(ReviewField::of),
        }
    }

    /// Turn a parsed document into the model, dropping anything this build
    /// cannot use instead of rejecting the whole file.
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
        let (history_width_rem, sidebar_width_rem, sidebar_collapsed, single_file, split) = self
            .layout
            .map_or((None, None, false, false, false), |layout| {
                (
                    valid_width(layout.history_width_rem),
                    valid_width(layout.sidebar_width_rem),
                    layout.sidebar_collapsed,
                    layout.single_file,
                    layout.split,
                )
            });
        let review = self.review.and_then(ReviewField::into_review);
        SavedWorkspace {
            recents,
            active,
            history_width_rem,
            sidebar_width_rem,
            sidebar_collapsed,
            single_file,
            split,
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
        }
    }

    /// The review this field describes, or nothing when it is not exactly one
    /// review this build can open.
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
                })),
        )
    }
}

/// The absolute form of a checkout a repository was opened by.
///
/// Opening a repository accepts a path relative to the working directory
/// (`.`, `../project`), and the summary keeps exactly the text that was typed.
/// That text would name something else — or nothing — to the next run, so the
/// state records the same location made absolute.
///
/// Only making it absolute is right, and deliberately not "cleaning" it:
/// `..` is a file-system operation, not text editing. In `root/alias/../project`
/// where `alias` is a symbolic link, the kernel follows the link and then steps
/// out of the link's target, which can be a different directory than
/// `root/project`. Resolving `..` here would rewrite which repository the path
/// names, so the path is stored — and later opened — exactly as the file system
/// reads it. `std::path::absolute` makes a relative path absolute against the
/// working directory without resolving `..` (it drops only `.`), and an
/// already-absolute path is kept as it was typed.
fn absolute_checkout(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }
    std::path::absolute(&path).unwrap_or(path)
}

/// Whether a text field is worth reading at all.
fn short_enough(value: &str) -> bool {
    value.len() <= MAX_STATE_TEXT
}

fn bounded(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_STATE_TEXT
}

/// Whether a saved checkout is a path that can be opened.
///
/// The application only restores absolute locations: a relative path would mean
/// something different in another working directory, and a path with an
/// interior NUL cannot name a directory.
fn usable_path(value: &str) -> bool {
    bounded(value) && !value.contains('\0') && Path::new(value).is_absolute()
}

/// Whether a saved width is a plausible layout choice.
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

    /// Supplemental codec invariant (the production UI seam covers restoration).
    #[test]
    fn a_saved_workspace_round_trips_through_its_file() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = WorkspaceStore::at(directory.path().join("workspace.json"));
        store.save(&saved()).expect("the state is written");
        assert_eq!(store.load(), saved());
    }

    /// Supplemental: the read bound is enforced before parsing.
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

    /// Supplemental: a malformed or newer document is nothing, not an error.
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

    /// Supplemental: a typed path is remembered as an absolute location that
    /// keeps every `..` the file system reads.
    ///
    /// Lexical `..` resolution is not a safe cleanup here: across a symbolic
    /// link it names a different directory than the one the open resolved to.
    /// The production scenario in `tests/integration/restore.rs` proves that with two real
    /// repositories and a real link; this pins the helper's own rule.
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
        // Made absolute against the working directory, `..` intact.
        let expected = cwd.join("..").join("sibling");
        assert_eq!(saved.recents()[0].worktree(), expected);
        assert_eq!(saved.active_worktree(), Some(expected.as_path()));

        // An absolute path is kept as it was typed, `..` and all: this is the
        // path the native open actually used.
        assert_eq!(
            absolute_checkout(PathBuf::from("/work/alias/../project")),
            PathBuf::from("/work/alias/../project")
        );
        assert_eq!(
            absolute_checkout(PathBuf::from("/../project")),
            PathBuf::from("/../project")
        );
        // Only the `.` components go, which no file system distinguishes.
        assert_eq!(
            absolute_checkout(PathBuf::from("/work/./project")),
            PathBuf::from("/work/project")
        );
    }

    /// Supplemental: only locations that round-trip exactly are remembered.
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

    /// Supplemental: a failed replacement leaves the previous state intact.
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

    /// Supplemental codec invariant: the review the reviewer was reading, its
    /// pinned revisions, its mode and its place come back exactly.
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

    /// The refs hidden in a repository's sidebar are kept with that
    /// repository, are not written when none are hidden, and a file written
    /// before they existed still loads.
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

    /// Every recent repository may hide as many refs as one may, and the file
    /// still fits its bound: the least recent repositories forget their eyes
    /// and folders first, and the most recent keeps its own.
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

    /// The branch a commit was chosen on is kept, is not written when there is
    /// none, and a file written without it still loads.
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

    /// How a review was started and what its commits are survive a save and a
    /// load, are not written when absent, and a kind this build does not know
    /// reads as a review of two named branches.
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

    /// What an update did comes back with the review it moved, and a state
    /// written before updates existed has none.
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
        // Without an update the key is not written at all.
        store
            .save(&saved().with_review(Some(branch_review())))
            .expect("saved");
        let text = std::fs::read_to_string(store.path()).expect("the file");
        assert!(!text.contains("\"update\""), "{text}");
    }

    /// The sidebar's width and collapsed state are remembered, and a file from
    /// before the sidebar (a layout with only the list column's width) loads
    /// with the sidebar expanded.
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

    /// How the reviewer reads is remembered with the layout, and a file from
    /// before it loads with every file in one scroll, unified.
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
        assert!(!loaded.single_file() && loaded.split());

        std::fs::write(
            &path,
            "{\"version\":2,\"layout\":{\"history_width_rem\":30}}",
        )
        .expect("a file from before the choices");
        let loaded = store.load();
        assert!(!loaded.single_file() && !loaded.split());
    }

    /// Supplemental: a file written before reviews were remembered still loads,
    /// and a file that names no single review this build can open drops only
    /// the review.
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

    /// Supplemental: a review whose text could not be read back is not written
    /// at all, so the write path never produces a file this build refuses.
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

    /// A repository on another host is saved with its host, as version 3; a
    /// workspace that never left this machine is still the version 2 file.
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
