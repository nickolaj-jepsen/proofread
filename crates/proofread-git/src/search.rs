//! A search of the history. Every commit of a scope is asked, not only the
//! rows a list has read, and a part at a time: the first matches can be shown
//! before the last commit is looked at, and not asking for the next part stops
//! it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use proofread_search::{Commit, Content, Now, Query, Side};

use crate::MAX_TEXT_SIDE_BYTES;
use crate::commit::find_renames;
use crate::history::{
    HistoryEntry, HistoryScope, RefTip, Walked, commit_at, entry_of, message_text,
    parents_can_change, start_after, subject_of, tips_by_commit, walk,
};
use crate::open::open_repository;
use crate::problem::Problem;

/// How many commits one read asks, unless it is told another number.
pub const HISTORY_SEARCH_LIMIT: usize = 1000;

const MAX_LIMIT: usize = 20_000;

/// The longest query a search takes, and the most reviews it is told of.
pub const MAX_QUERY_BYTES: usize = 4096;
pub const MAX_REVIEWS: usize = 4096;

/// What one thread of a read spends on the changes of commits before the read
/// hands back what it has: one for each commit whose files are compared with
/// its parent's, and one more for each file read for its lines. A search for
/// content then answers several times a second, however large its commits are.
const CHANGE_BUDGET: usize = 150;

/// Reading the changes of commits is most of a search's time and each is read
/// apart from the others, so a read that looks into them is shared out.
const MAX_THREADS: usize = 8;

/// What to look for, and what only the reviewer's side knows: the time there,
/// and which commits a finished review covered.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistorySearch {
    query: String,
    seconds: i64,
    utc_offset: i32,
    reviewed: Vec<(String, String)>,
}

impl HistorySearch {
    /// `seconds` is now, since 1970 in UTC, and `utc_offset` the reviewer's
    /// distance from UTC in seconds, positive to the east: `after:` and
    /// `before:` count from them.
    pub fn new(query: impl Into<String>, seconds: i64, utc_offset: i32) -> Self {
        Self {
            query: query.into(),
            seconds,
            utc_offset,
            reviewed: Vec::new(),
        }
    }

    /// Adds a finished review of the commits after `base` up to `head`, for
    /// `is:reviewed`. Commits this repository does not hold count for nothing.
    #[must_use]
    pub fn reviewed(mut self, base: impl Into<String>, head: impl Into<String>) -> Self {
        self.reviewed.push((base.into(), head.into()));
        self
    }

    pub fn query(&self) -> &str {
        &self.query
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "HistoryMatchFields")]
pub struct HistoryMatch {
    entry: HistoryEntry,
    subject: Vec<Range<usize>>,
    lines: usize,
}

#[derive(serde::Deserialize)]
struct HistoryMatchFields {
    entry: HistoryEntry,
    subject: Vec<Range<usize>>,
    lines: usize,
}

/// Whoever shows a match cuts the subject at these places, so one that names
/// places the subject does not have is refused.
impl TryFrom<HistoryMatchFields> for HistoryMatch {
    type Error = String;

    fn try_from(fields: HistoryMatchFields) -> Result<Self, Self::Error> {
        let subject = fields.entry.subject();
        let mut from = 0;
        for found in &fields.subject {
            let is_in_order = from <= found.start && found.start < found.end;
            if !is_in_order
                || !subject.is_char_boundary(found.start)
                || !subject.is_char_boundary(found.end)
            {
                return Err(format!(
                    "a match at {found:?} is nowhere in a subject of {} bytes",
                    subject.len()
                ));
            }
            from = found.end;
        }
        Ok(Self {
            entry: fields.entry,
            subject: fields.subject,
            lines: fields.lines,
        })
    }
}

impl HistoryMatch {
    pub fn entry(&self) -> &HistoryEntry {
        &self.entry
    }

    /// Where the query's words are in the subject, in bytes, sorted and
    /// without overlaps.
    pub fn subject(&self) -> &[Range<usize>] {
        &self.subject
    }

    /// In how many lines of the commit's change the content terms are.
    pub fn lines(&self) -> usize {
        self.lines
    }
}

/// The matches among the commits one read asked.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "HistorySearchPageFields")]
pub struct HistorySearchPage {
    matches: Vec<HistoryMatch>,
    searched: usize,
    total: usize,
    next: Option<String>,
    unknown_refs: Vec<String>,
    unread: usize,
}

#[derive(serde::Deserialize)]
struct HistorySearchPageFields {
    matches: Vec<HistoryMatch>,
    searched: usize,
    total: usize,
    next: Option<String>,
    unknown_refs: Vec<String>,
    unread: usize,
}

impl TryFrom<HistorySearchPageFields> for HistorySearchPage {
    type Error = String;

    fn try_from(fields: HistorySearchPageFields) -> Result<Self, Self::Error> {
        let asked = fields.matches.len().saturating_add(fields.unread);
        if fields.searched > fields.total || asked > fields.searched {
            return Err(format!(
                "a search that asked {} of {} commits claims {} matches and {} it could not read",
                fields.searched,
                fields.total,
                fields.matches.len(),
                fields.unread
            ));
        }
        if fields.next.is_some() != (fields.searched < fields.total) {
            return Err(format!(
                "a search that asked {} of {} commits {}",
                fields.searched,
                fields.total,
                match fields.next {
                    Some(_) => "says where to go on",
                    None => "does not say where to go on",
                }
            ));
        }
        Ok(Self {
            matches: fields.matches,
            searched: fields.searched,
            total: fields.total,
            next: fields.next,
            unknown_refs: fields.unknown_refs,
            unread: fields.unread,
        })
    }
}

impl HistorySearchPage {
    /// Newest first, as the history lists them.
    pub fn matches(&self) -> &[HistoryMatch] {
        &self.matches
    }

    /// How many commits of the scope have been asked, this read's included.
    pub fn searched(&self) -> usize {
        self.searched
    }

    pub fn total(&self) -> usize {
        self.total
    }

    /// What to give the next read as `after`; `None` once every commit has
    /// been asked.
    pub fn next(&self) -> Option<&str> {
        self.next.as_deref()
    }

    /// What `on:` named that is no branch or tag here. Such a term is asked of
    /// no commit.
    pub fn unknown_refs(&self) -> &[String] {
        &self.unknown_refs
    }

    /// How many commits of this read could not be looked into, and so are not
    /// among the matches.
    pub fn unread(&self) -> usize {
        self.unread
    }

    /// A count from another machine is kept below what a list can hold.
    #[must_use]
    pub fn with_total_at_most(mut self, most: usize) -> Self {
        self.total = self.total.min(most).max(self.searched);
        self
    }
}

/// Asks up to `limit` commits of `scope`, from the newest or from the one
/// after `after`, which is the [`HistorySearchPage::next`] of the read before.
/// A read that looks into changes can end before `limit`.
pub fn search_history(
    path: impl AsRef<Path>,
    scope: HistoryScope<'_>,
    search: &HistorySearch,
    after: Option<&str>,
    limit: usize,
) -> Result<HistorySearchPage, Problem> {
    if search.query.len() > MAX_QUERY_BYTES {
        return Err(Problem::new(format!(
            "A search is at most {MAX_QUERY_BYTES} bytes long."
        )));
    }
    if search.reviewed.len() > MAX_REVIEWS {
        return Err(Problem::new(format!(
            "A search can be told of at most {MAX_REVIEWS} reviews."
        )));
    }
    let repository = open_repository(path.as_ref())?;
    let limit = limit.clamp(1, MAX_LIMIT);
    let query = Query::parse(&search.query);
    let Walked { order, ref_tips } = walk(&repository, path.as_ref(), scope)?;
    let (on, mut unknown_refs) = tips_named(&ref_tips, &query.on());
    let (not_on, unknown) = tips_named(&ref_tips, &query.not_on());
    unknown_refs.extend(unknown);
    let order = order.unwrap_or_else(|| Arc::from([]));
    let start = match order.len() {
        0 => 0,
        _ => start_after(&order, after)?,
    };
    let end = start.saturating_add(limit).min(order.len());

    let reach_of = |from: Vec<git2::Oid>| match from.is_empty() {
        true => Ok(None),
        false => reach(&repository, vec![(from, Vec::new())]).map(Some),
    };
    let within = reach_of(on)?;
    let outside = reach_of(not_on)?;
    let reviewed = match query.has_reviewed() {
        true => Some(reach(&repository, reviews(&search.reviewed))?),
        false => None,
    };
    let looks_into = query.has_content() || query.has_paths();
    // One is left to whoever is waiting for the answer.
    let threads = match looks_into {
        true => std::thread::available_parallelism()
            .map_or(1, |cores| cores.get() - 1)
            .clamp(1, MAX_THREADS),
        false => 1,
    };
    let part = Part {
        order: &order[..end],
        next: AtomicUsize::new(start),
        spent: AtomicUsize::new(0),
        budget: CHANGE_BUDGET * threads,
        query: &query,
        now: Now::new(search.seconds, search.utc_offset),
        within: within.as_deref(),
        outside: outside.as_deref(),
        reviewed: reviewed.as_deref(),
        looks_into,
        tips_at: tips_by_commit(&ref_tips),
        held: Mutex::new(HashMap::new()),
    };
    let path = path.as_ref();
    let asked = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads)
            // A repository is one thread's.
            .map(|_| scope.spawn(|| part.ask(&open_repository(path)?)))
            .collect();
        let mut asked = vec![part.ask(&repository)];
        for other in others {
            asked.push(
                other
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            );
        }
        asked
    });
    let mut matches = Vec::new();
    let mut unread = 0;
    for asked in asked {
        let asked = asked?;
        matches.extend(asked.matches);
        unread += asked.unread;
    }
    matches.sort_by_key(|(at, _)| *at);
    let at = part.next.load(Ordering::Relaxed).min(end);
    Ok(HistorySearchPage {
        matches: matches.into_iter().map(|(_, found)| found).collect(),
        searched: at,
        total: order.len(),
        next: (at < order.len()).then(|| order[at - 1].to_string()),
        unknown_refs,
        unread,
    })
}

/// The commits one read asks, taken one after another by each of its threads:
/// whatever was taken is asked, so what the read answers for has no gaps.
struct Part<'a> {
    order: &'a [git2::Oid],
    /// The place in `order` nobody has taken yet.
    next: AtomicUsize,
    /// Of `budget`, by every thread.
    spent: AtomicUsize,
    budget: usize,
    query: &'a Query,
    now: Now,
    within: Option<&'a HashSet<git2::Oid>>,
    outside: Option<&'a HashSet<git2::Oid>>,
    reviewed: Option<&'a HashSet<git2::Oid>>,
    looks_into: bool,
    tips_at: HashMap<&'a str, Vec<&'a RefTip>>,
    /// Whether a term is anywhere in a file, as one added and as one removed.
    /// A file a commit leaves is the one its parent came to, so each is asked
    /// twice and read once.
    held: Mutex<HashMap<git2::Oid, (bool, bool)>>,
}

#[derive(Default)]
struct Asked {
    /// With the place of each in the order.
    matches: Vec<(usize, HistoryMatch)>,
    unread: usize,
}

impl Part<'_> {
    fn ask(&self, repository: &git2::Repository) -> Result<Asked, Problem> {
        let mut asked = Asked::default();
        while self.spent.load(Ordering::Relaxed) < self.budget {
            let at = self.next.fetch_add(1, Ordering::Relaxed);
            let Some(&oid) = self.order.get(at) else {
                break;
            };
            match self.ask_commit(repository, oid) {
                Ok(Some(found)) => asked.matches.push((at, found)),
                Ok(None) => {}
                Err(Unasked::Unread) => asked.unread += 1,
                Err(Unasked::Problem(problem)) => {
                    // Nobody takes another commit.
                    self.spent.store(usize::MAX, Ordering::Relaxed);
                    return Err(problem);
                }
            }
        }
        Ok(asked)
    }

    fn ask_commit(
        &self,
        repository: &git2::Repository,
        oid: git2::Oid,
    ) -> Result<Option<HistoryMatch>, Unasked> {
        let commit = commit_at(repository, oid).map_err(Unasked::Problem)?;
        let id = oid.to_string();
        let subject = subject_of(&commit);
        let message = message_text(&commit);
        let author = commit.author();
        let is_merge = commit.parent_count() > 1;
        let holds = |commits: Option<&HashSet<git2::Oid>>| commits.map(|held| held.contains(&oid));
        let facts = Commit::new(
            &id,
            &subject,
            body_of(&message),
            author.name().unwrap_or(""),
            author.when().seconds(),
        )
        .merge(is_merge)
        .reviewed(holds(self.reviewed) == Some(true));
        let Some(found) = self.query.matches(&facts, self.now) else {
            return Ok(None);
        };
        if holds(self.within) == Some(false) || holds(self.outside) == Some(true) {
            return Ok(None);
        }
        let lines = match self.looks_into {
            false => 0,
            // What a merge brings in is in the commits it merges.
            true if is_merge => return Ok(None),
            true => match self.lines_of(repository, &commit) {
                Ok(Some(lines)) => lines,
                Ok(None) => return Ok(None),
                Err(_) => return Err(Unasked::Unread),
            },
        };
        Ok(Some(HistoryMatch {
            entry: entry_of(&commit, &self.tips_at),
            subject: found.subject().to_vec(),
            lines,
        }))
    }
}

enum Unasked {
    /// The commit's change could not be read: it is counted and left out.
    Unread,
    /// The commit itself could not be read: the search has no answer.
    Problem(Problem),
}

/// What follows the subject, as the commit page shows it.
fn body_of(message: &str) -> &str {
    let rest = message.split_once('\n').map_or("", |(_, rest)| rest);
    rest.strip_prefix('\n').unwrap_or(rest).trim_end()
}

/// The tips with these names, short (`main`, `origin/main`, `v1`) or whole
/// (`refs/heads/main`), and the names that are nobody's.
fn tips_named(ref_tips: &[RefTip], names: &[&str]) -> (Vec<git2::Oid>, Vec<String>) {
    let mut tips = Vec::new();
    let mut unknown = Vec::new();
    for name in names {
        let named = ref_tips
            .iter()
            .filter(|tip| tip.display() == *name || tip.name() == *name)
            .filter_map(|tip| git2::Oid::from_str(tip.oid()).ok());
        let before = tips.len();
        tips.extend(named);
        if tips.len() == before {
            unknown.push((*name).to_owned());
        }
    }
    (tips, unknown)
}

fn reviews(ranges: &[(String, String)]) -> Walks {
    let ids = |(base, head): &(String, String)| {
        Some((
            vec![git2::Oid::from_str(head).ok()?],
            vec![git2::Oid::from_str(base).ok()?],
        ))
    };
    ranges.iter().filter_map(ids).collect()
}

/// Each walk reaches what its first commits reach and its second do not.
type Walks = Vec<(Vec<git2::Oid>, Vec<git2::Oid>)>;

/// What some walks reach, kept because a search is read in many parts and
/// each would walk the same commits again.
struct KeptReach {
    repository: PathBuf,
    walks: Walks,
    commits: Arc<HashSet<git2::Oid>>,
}

/// `on:`, `-on:` and the reviewed commits of one search.
const KEPT_REACHES: usize = 3;

static REACHES: Mutex<Vec<KeptReach>> = Mutex::new(Vec::new());

fn reach(repository: &git2::Repository, walks: Walks) -> Result<Arc<HashSet<git2::Oid>>, Problem> {
    let keeps = !parents_can_change(repository);
    if keeps {
        let mut kept = REACHES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = kept
            .iter()
            .position(|held| held.repository == repository.commondir() && held.walks == walks)
        {
            let held = kept.remove(at);
            let commits = Arc::clone(&held.commits);
            kept.push(held);
            return Ok(commits);
        }
    }
    let mut commits = HashSet::new();
    for (from, not_from) in &walks {
        let mut walk = repository
            .revwalk()
            .map_err(|error| Problem::new(format!("The history could not be walked: {error}")))?;
        // A commit this repository does not hold is in none of its history.
        let is_held = from.iter().all(|oid| walk.push(*oid).is_ok())
            && not_from.iter().all(|oid| walk.hide(*oid).is_ok());
        if is_held {
            commits.extend(walk.filter_map(Result::ok));
        }
    }
    let commits = Arc::new(commits);
    if keeps && !parents_can_change(repository) {
        let mut kept = REACHES.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= KEPT_REACHES {
            kept.remove(0);
        }
        kept.push(KeptReach {
            repository: repository.commondir().to_path_buf(),
            walks,
            commits: Arc::clone(&commits),
        });
    }
    Ok(commits)
}

impl Part<'_> {
    /// In how many lines of what the commit changes from its first parent the
    /// content terms are; `None` when its files or its lines do not match.
    fn lines_of(
        &self,
        repository: &git2::Repository,
        commit: &git2::Commit<'_>,
    ) -> Result<Option<usize>, git2::Error> {
        let query = self.query;
        self.spent.fetch_add(1, Ordering::Relaxed);
        let baseline = match commit.parent_count() {
            0 => None,
            _ => Some(commit.parent(0)?.tree()?),
        };
        let tree = commit.tree()?;
        let mut options = git2::DiffOptions::new();
        options.include_typechange(true);
        if !query.has_content() {
            // Without rename detection a moved file is one removed and one
            // added, and both paths are asked either way.
            let diff =
                repository.diff_tree_to_tree(baseline.as_ref(), Some(&tree), Some(&mut options))?;
            let touches = diff.deltas().any(|delta| accepts(query, &delta));
            return Ok(touches.then_some(0));
        }
        options.max_size(MAX_TEXT_SIDE_BYTES as i64);
        options.context_lines(0);
        let mut diff =
            repository.diff_tree_to_tree(baseline.as_ref(), Some(&tree), Some(&mut options))?;
        // A file that only moved adds and removes no line. Finding out reads
        // the files, so it is asked only where one went and one came.
        let has = |status| diff.deltas().any(|delta| delta.status() == status);
        if has(git2::Delta::Added) && has(git2::Delta::Deleted) {
            find_renames(repository, &mut diff)?;
        }
        let mut content = query.content();
        let mut lines = 0;
        let mut touches = false;
        for (at, delta) in diff.deltas().enumerate() {
            if !accepts(query, &delta) {
                continue;
            }
            touches = true;
            self.spent.fetch_add(1, Ordering::Relaxed);
            // Telling which lines changed costs far more than reading a file.
            if !self.holds(repository, &content, &delta.old_file()).1
                && !self.holds(repository, &content, &delta.new_file()).0
            {
                continue;
            }
            // A file that is not text has no lines.
            let Some(patch) = git2::Patch::from_diff(&diff, at)? else {
                continue;
            };
            for hunk in 0..patch.num_hunks() {
                for line in 0..patch.num_lines_in_hunk(hunk)? {
                    let line = patch.line_in_hunk(hunk, line)?;
                    let side = match line.origin() {
                        '+' => Side::Added,
                        '-' => Side::Removed,
                        _ => continue,
                    };
                    let text = String::from_utf8_lossy(line.content());
                    let text = text.strip_suffix('\n').unwrap_or(&text);
                    let text = text.strip_suffix('\r').unwrap_or(text);
                    if !content.line(side, text).is_empty() {
                        lines += 1;
                    }
                }
            }
        }
        let is_found = (touches || !query.has_paths()) && content.is_found();
        Ok(is_found.then_some(lines))
    }

    /// Whether a content term is anywhere in one side of a changed file: as a
    /// line added, then as one removed. A side that cannot be read says yes,
    /// and its lines are then looked at.
    fn holds(
        &self,
        repository: &git2::Repository,
        content: &Content<'_>,
        file: &git2::DiffFile<'_>,
    ) -> (bool, bool) {
        let id = file.id();
        if id.is_zero() {
            return (false, false);
        }
        let held = || self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sides) = held().get(&id) {
            return *sides;
        }
        // Read with nothing held: two threads may read one file, never wait.
        let sides = match repository.find_blob(id) {
            Err(_) => (true, true),
            // The comparison gives such a file no lines either.
            Ok(blob) if blob.size() > MAX_TEXT_SIDE_BYTES || blob.is_binary() => (false, false),
            Ok(blob) => {
                let text = String::from_utf8_lossy(blob.content());
                (
                    content.is_in(Side::Added, &text),
                    content.is_in(Side::Removed, &text),
                )
            }
        };
        held().insert(id, sides);
        sides
    }
}

fn accepts(query: &Query, delta: &git2::DiffDelta<'_>) -> bool {
    [delta.new_file().path(), delta.old_file().path()]
        .into_iter()
        .flatten()
        .any(|path| query.accepts_path(&path.to_string_lossy()))
}
