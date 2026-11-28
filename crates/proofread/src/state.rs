//! The application-owned workspace state kept between runs.
//!
//! What a restart may bring back is deliberately narrow: the repositories the
//! reviewer visited, the worktree they were last in, and the width they gave the
//! history pane. Nothing here describes a review — no selected commit, parent,
//! tool, plugin approval, comment, or checkout request is written, because those
//! belong to the session that produced them and to owners that outlive a
//! restart only by being read again.
//!
//! The file lives in the standard per-user state directory, outside every
//! repository, and is written atomically: a torn write can lose the latest
//! change but never the state already on disk. Reading is bounded and tolerant
//! by design — a missing, unreadable, oversized, malformed, or newer-versioned
//! file means "nothing saved", never a failed start.

use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// The only document version this build writes and understands.
const STATE_VERSION: u32 = 1;

/// The most bytes this owner will read or write.
///
/// The largest document the field bounds below allow is under half of this, so
/// everything this build writes can be read back; the cap exists so a corrupted
/// or hostile file is refused before it is parsed, not so that normal state can
/// approach it.
const MAX_STATE_BYTES: usize = 256 * 1024;

/// The longest path, repository identity, or name kept.
const MAX_STATE_TEXT: usize = 4096;

/// How many visited repositories are kept, most recent first.
///
/// It matches the in-memory navigation list: a picker that remembers more than
/// the workspace can show would have entries nothing ever selects.
const MAX_RECENT_REPOSITORIES: usize = 8;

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
/// standard per-user location, and a test root supplies its own temporary one.
/// A store is a plain location, not a configuration format, and this owner
/// writes only that one file: it reads no repository through it and discovers no
/// other path. It also does not police the location — a host that named a
/// directory inside a repository would get exactly that — so the trustworthy
/// location is the resolved standard one ([`Self::from_environment`]) or one the
/// host chose deliberately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    /// Use an explicit state file.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The standard per-user location:
    /// `${XDG_STATE_HOME:-$HOME/.local/state}/proofread/workspace.json`.
    ///
    /// Only an absolute `XDG_STATE_HOME` or `HOME` is used, so the file cannot
    /// land beside whatever directory the process was started in. A host with no
    /// usable state directory still runs; it simply has nowhere to remember
    /// anything, rather than writing into the working directory.
    pub fn from_environment() -> Option<Self> {
        let state_home = std::env::var_os("XDG_STATE_HOME");
        let home = std::env::var_os("HOME");
        let directory = state_directory(state_home.as_deref(), home.as_deref())?;
        Some(Self::at(directory.join("proofread").join("workspace.json")))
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
    pub(crate) fn load(&self) -> SavedWorkspace {
        let Ok(file) = std::fs::File::open(&self.path) else {
            return SavedWorkspace::default();
        };
        // Bound the read before allocating: a file that grew past the cap is
        // refused even though the earlier metadata may have looked small.
        let mut text = String::new();
        let mut bounded = file.take(MAX_STATE_BYTES as u64 + 1);
        if bounded.read_to_string(&mut text).is_err() || text.len() > MAX_STATE_BYTES {
            return SavedWorkspace::default();
        }
        let Ok(document) = serde_json::from_str::<Document>(&text) else {
            return SavedWorkspace::default();
        };
        if document.version != STATE_VERSION {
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
    pub(crate) fn save(&self, saved: &SavedWorkspace) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(&Document::from_saved(saved))
            .map_err(std::io::Error::other)?;
        if text.len() > MAX_STATE_BYTES {
            return Err(std::io::Error::other(
                "the workspace state exceeded its own read bound",
            ));
        }
        replace_atomically(&self.path, text.as_bytes())
    }
}

/// The standard state directory from explicit environment values.
///
/// `XDG_STATE_HOME` wins when it names an absolute directory; otherwise
/// `$HOME/.local/state` is used when `HOME` is absolute. Empty and relative
/// values are ignored, as the base-directory specification requires: a relative
/// value resolves against the working directory, and a reviewer who started the
/// application from inside a repository would then get an application-owned
/// file inside it. When neither variable names an absolute directory this host
/// keeps no state at all.
fn state_directory(xdg_state_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    fn absolute(value: Option<&OsStr>) -> Option<&Path> {
        let value = value?;
        if value.is_empty() {
            return None;
        }
        let path = Path::new(value);
        path.is_absolute().then_some(path)
    }

    if let Some(state_home) = absolute(xdg_state_home) {
        return Some(state_home.to_path_buf());
    }
    absolute(home).map(|home| home.join(".local/state"))
}

/// Write `bytes` over `path` without ever leaving it half written.
pub(crate) fn replace_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

    let Some(parent) = path.parent() else {
        return Err(std::io::Error::other("the state file has no directory"));
    };
    let Some(name) = path.file_name() else {
        return Err(std::io::Error::other("the state file has no name"));
    };
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".{}.{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        // The bytes are on disk before the rename publishes them.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return written;
    }
    // Make the rename itself durable. A directory that cannot be synced does
    // not undo the replacement that already happened.
    if let Ok(directory) = std::fs::File::open(parent) {
        let _ = directory.sync_all();
    }
    Ok(())
}

/// What a restart may bring back, in the order it is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SavedWorkspace {
    recents: Vec<SavedRepository>,
    active: Option<SavedWorktree>,
    history_width_rem: Option<f32>,
}

impl SavedWorkspace {
    pub(crate) fn new(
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
        }
    }

    /// Visited repositories, most recent first.
    pub(crate) fn recents(&self) -> &[SavedRepository] {
        &self.recents
    }

    /// The checkout the last run was in, when it had one open.
    ///
    /// Visiting a repository without being in one — a dragged divider, a picker
    /// entry that was never opened — does not reopen anything on the next start.
    pub(crate) fn active_worktree(&self) -> Option<&Path> {
        self.active.as_ref().map(|active| active.worktree())
    }

    /// The repository identity the active checkout belonged to.
    pub(crate) fn active_repository(&self) -> Option<&str> {
        self.active.as_ref().map(SavedWorktree::repository)
    }

    /// The history width the reviewer last chose, in rems.
    pub(crate) fn history_width_rem(&self) -> Option<f32> {
        self.history_width_rem
    }
}

/// One visited repository: the shared identity, its name, and the checkout the
/// reviewer was last in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedRepository {
    repository: String,
    name: String,
    worktree: PathBuf,
}

impl SavedRepository {
    pub(crate) fn new(
        repository: impl Into<String>,
        name: impl Into<String>,
        worktree: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repository: repository.into(),
            name: name.into(),
            worktree: absolute_checkout(worktree.into()),
        }
    }

    /// The canonical shared-repository identity.
    pub(crate) fn repository(&self) -> &str {
        &self.repository
    }

    /// The repository's own name, shared by every checkout.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The checkout to open to return to this repository.
    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
    }
}

/// The checkout a restart reopens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedWorktree {
    repository: String,
    worktree: PathBuf,
}

impl SavedWorktree {
    pub(crate) fn new(repository: impl Into<String>, worktree: impl Into<PathBuf>) -> Self {
        Self {
            repository: repository.into(),
            worktree: absolute_checkout(worktree.into()),
        }
    }

    /// The canonical shared-repository identity the checkout belongs to.
    pub(crate) fn repository(&self) -> &str {
        &self.repository
    }

    /// The checkout path, read again on restart rather than trusted.
    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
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
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RepositoryField {
    repository: String,
    name: String,
    worktree: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WorktreeField {
    repository: String,
    worktree: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LayoutField {
    history_width_rem: f32,
}

impl Document {
    fn from_saved(saved: &SavedWorkspace) -> Self {
        Self {
            version: STATE_VERSION,
            recent_repositories: saved
                .recents
                .iter()
                .map(|entry| RepositoryField {
                    repository: entry.repository.clone(),
                    name: entry.name.clone(),
                    worktree: entry.worktree.to_string_lossy().into_owned(),
                })
                .collect(),
            active: saved.active.as_ref().map(|active| WorktreeField {
                repository: active.repository.clone(),
                worktree: active.worktree.to_string_lossy().into_owned(),
            }),
            layout: saved
                .history_width_rem
                .map(|history_width_rem| LayoutField { history_width_rem }),
        }
    }

    /// Turn a parsed document into the model, dropping anything this build
    /// cannot use instead of rejecting the whole file.
    fn into_saved(self) -> SavedWorkspace {
        let recents: Vec<SavedRepository> = self
            .recent_repositories
            .into_iter()
            .filter(|entry| {
                bounded(&entry.repository) && bounded(&entry.name) && usable_path(&entry.worktree)
            })
            .map(|entry| {
                SavedRepository::new(entry.repository, entry.name, PathBuf::from(entry.worktree))
            })
            .take(MAX_RECENT_REPOSITORIES)
            .collect();
        let active = self
            .active
            .filter(|entry| bounded(&entry.repository) && usable_path(&entry.worktree))
            .map(|entry| SavedWorktree::new(entry.repository, PathBuf::from(entry.worktree)));
        let history_width_rem = self
            .layout
            .and_then(|layout| valid_width(Some(layout.history_width_rem)));
        SavedWorkspace {
            recents,
            active,
            history_width_rem,
        }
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

    /// The state directory is chosen only from absolute, non-empty values.
    ///
    /// A relative `XDG_STATE_HOME` (or `HOME`) would place an
    /// application-owned file relative to whatever directory the process was
    /// started in — the reviewer's repository, for a `cargo run` inside one —
    /// which is exactly what the base-directory specification forbids and what
    /// this resolver must refuse.
    #[test]
    fn the_standard_state_directory_accepts_only_absolute_locations() {
        let value = |text: &str| std::ffi::OsString::from(text);
        let resolve = |state: Option<&str>, home: Option<&str>| {
            state_directory(state.map(value).as_deref(), home.map(value).as_deref())
        };

        assert_eq!(
            resolve(Some("/var/state"), Some("/home/reviewer")),
            Some(PathBuf::from("/var/state")),
            "an absolute XDG_STATE_HOME wins"
        );
        assert_eq!(
            resolve(Some(""), Some("/home/reviewer")),
            Some(PathBuf::from("/home/reviewer/.local/state")),
            "an empty XDG_STATE_HOME falls back to an absolute HOME"
        );
        assert_eq!(
            resolve(Some(".local/state"), Some("/home/reviewer")),
            Some(PathBuf::from("/home/reviewer/.local/state")),
            "a relative XDG_STATE_HOME is ignored, as the XDG specification requires"
        );
        assert_eq!(
            resolve(Some("state"), None),
            None,
            "a relative XDG_STATE_HOME with no HOME resolves to nothing"
        );
        assert_eq!(
            resolve(None, Some("home/reviewer")),
            None,
            "a relative HOME resolves to nothing"
        );
        assert_eq!(resolve(None, Some("")), None, "an empty HOME is nothing");
        assert_eq!(resolve(None, None), None, "no environment is nothing");
        assert_eq!(
            resolve(Some("."), Some(".")),
            None,
            "the working directory is never the state directory"
        );
    }

    /// The resolver behind [`StateStore::from_environment`] can only produce an
    /// absolute path, whatever this host's own environment holds.
    #[test]
    fn the_environment_store_is_absolute_when_it_exists() {
        if let Some(store) = StateStore::from_environment() {
            assert!(
                store.path().is_absolute(),
                "a resolved store is never relative: {:?}",
                store.path()
            );
            assert!(
                store.path().ends_with("proofread/workspace.json"),
                "the resolved store keeps its standard file name: {:?}",
                store.path()
            );
        }
    }

    /// Supplemental codec invariant (the production UI seam covers restoration).
    #[test]
    fn a_saved_workspace_round_trips_through_its_file() {
        let directory = TempDir::new().expect("a temporary directory");
        let store = StateStore::at(directory.path().join("workspace.json"));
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
            StateStore::at(&path).load(),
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
        assert_eq!(StateStore::at(&path).load(), SavedWorkspace::default());
        std::fs::write(
            &path,
            "{\"version\":2,\"layout\":{\"history_width_rem\":22}}",
        )
        .expect("a newer file");
        assert_eq!(StateStore::at(&path).load(), SavedWorkspace::default());
        std::fs::write(
            &path,
            "{\"version\":1,\"layout\":{\"history_width_rem\":-4}}",
        )
        .expect("an implausible width");
        assert_eq!(
            StateStore::at(&path).load().history_width_rem(),
            None,
            "an impossible width is dropped, the rest of the document is kept"
        );
    }

    /// Supplemental: a typed path is remembered as an absolute location that
    /// keeps every `..` the file system reads.
    ///
    /// Lexical `..` resolution is not a safe cleanup here: across a symbolic
    /// link it names a different directory than the one the open resolved to.
    /// The production scenario in `tests/restore.rs` proves that with two real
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
        let store = StateStore::at(directory.path().join("workspace.json"));
        store.save(&saved()).expect("the first state is written");
        let unwritable = StateStore::at(directory.path().join("workspace.json/inside.json"));
        assert!(
            unwritable
                .save(&SavedWorkspace::new(Vec::new(), None, None))
                .is_err(),
            "a path below a file cannot be written"
        );
        assert_eq!(store.load(), saved(), "the earlier state is still there");
    }
}
