//! Bounded, incremental history: one page of commits reachable from `HEAD`.
//!
//! A repository with a long history must not be read into memory at once. The
//! adapter walks commits newest first, returns at most one page, and says
//! whether another page exists. The caller asks for the next page by naming the
//! last commit it received, so paging is anchored to a commit identity rather
//! than to a count that a concurrent ref change could shift.

use std::path::Path;

use proofread_review::ComparisonId;

use crate::commit_comparison_id;
use crate::open::{open_repository, short};
use crate::problem::Problem;
use crate::time::format_timestamp;

/// How many commits one history page holds.
pub const HISTORY_PAGE_SIZE: usize = 50;

/// The most commits one request may ask for.
const MAX_PAGE: usize = 500;

/// One commit row: its identity, its message's first line, and its author.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    oid: String,
    short_oid: String,
    subject: String,
    author: String,
    authored_at: String,
}

impl HistoryEntry {
    /// The full commit identity.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// The abbreviated commit identity shown in the row.
    pub fn short_oid(&self) -> &str {
        &self.short_oid
    }

    /// The commit's first message line.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// Who authored the commit.
    pub fn author(&self) -> &str {
        &self.author
    }

    /// When the commit was authored, in its own timezone.
    pub fn authored_at(&self) -> &str {
        &self.authored_at
    }

    /// The comparison identity this commit is reviewed under.
    pub fn comparison_id(&self) -> ComparisonId {
        commit_comparison_id(&self.oid)
    }
}

/// One bounded page of history, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPage {
    entries: Vec<HistoryEntry>,
    has_more: bool,
}

impl HistoryPage {
    /// The commits on this page, newest first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// Whether commits remain after this page.
    pub fn has_more(&self) -> bool {
        self.has_more
    }

    /// A page with no commits.
    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            has_more: false,
        }
    }
}

/// Read one page of commits reachable from `HEAD`, newest first.
///
/// `after` is the last commit of the previous page: the walk resumes below it,
/// so paging never repeats or skips a row while the history is unchanged. A
/// cursor that no longer exists — the history was rewritten — is reported
/// rather than silently restarting at the first page.
pub fn read_history(
    path: impl AsRef<Path>,
    after: Option<&str>,
    limit: usize,
) -> Result<HistoryPage, Problem> {
    let repository = open_repository(path.as_ref())?;
    let limit = limit.clamp(1, MAX_PAGE);
    let mut walk = repository
        .revwalk()
        .map_err(|error| Problem::new(format!("The history could not be walked: {error}")))?;
    // Newest first, with parents kept after their children so a page boundary
    // never lands inside one commit's own chain out of order.
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(|error| Problem::new(format!("The history could not be sorted: {error}")))?;
    // An unborn repository has no commit to walk, so an empty page is the
    // honest answer. A `HEAD` that exists but cannot be read or resolved is a
    // failure and is reported as one: "no commits" would hide a broken checkout.
    let unborn = repository
        .is_empty()
        .map_err(|error| Problem::new(format!("`HEAD` could not be read: {error}")))?;
    if unborn {
        return Ok(HistoryPage::empty());
    }
    walk.push_head().map_err(|error| {
        Problem::new(format!(
            "The commits reachable from `HEAD` could not be read: {error}"
        ))
    })?;

    let mut entries = Vec::with_capacity(limit);
    let mut passed_cursor = after.is_none();
    let mut cursor_seen = after.is_none();
    let mut has_more = false;
    for next in walk {
        let oid =
            next.map_err(|error| Problem::new(format!("A commit could not be read: {error}")))?;
        let id = oid.to_string();
        if !passed_cursor {
            if after == Some(id.as_str()) {
                passed_cursor = true;
                cursor_seen = true;
            }
            continue;
        }
        if entries.len() == limit {
            has_more = true;
            break;
        }
        let commit = repository
            .find_commit(oid)
            .map_err(|error| Problem::new(format!("Commit {id} could not be read: {error}")))?;
        let author = commit.author();
        entries.push(HistoryEntry {
            short_oid: short(&id),
            oid: id,
            subject: subject_of(&commit),
            author: author.name().unwrap_or("unknown author").to_owned(),
            authored_at: {
                let when = author.when();
                format_timestamp(when.seconds(), when.offset_minutes())
            },
        });
    }
    if !cursor_seen {
        return Err(Problem::new(
            "The history changed since this page was read; reopen the repository to continue.",
        ));
    }
    Ok(HistoryPage { entries, has_more })
}

/// A commit's first message line, which is what a history row shows.
fn subject_of(commit: &git2::Commit<'_>) -> String {
    match commit.summary() {
        Ok(Some(summary)) => summary.to_owned(),
        _ => message_text(commit).lines().next().unwrap_or("").to_owned(),
    }
}

/// A commit's whole message, falling back to a lossy decode of non-UTF-8 bytes.
pub(crate) fn message_text(commit: &git2::Commit<'_>) -> String {
    commit
        .message()
        .map(str::to_owned)
        .unwrap_or_else(|_| String::from_utf8_lossy(commit.message_bytes()).into_owned())
}
