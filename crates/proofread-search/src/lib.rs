//! What a reviewer types to search the history of a repository, read once and
//! then asked of each commit. Nothing here reads a repository: the caller
//! brings each commit's text, the paths it touches and the lines it changes.
//!
//! - A word is looked for in the subject and the description. Written in lower
//!   case it finds any case; with a capital in it, only that case. Four or
//!   more hex digits also find a commit by the start of its id.
//! - `"a phrase"` is its words in that order, `/pattern/` a regular expression.
//! - `content:` is text in a line the commit adds or removes, `added:` and
//!   `removed:` in only the one kind. Each takes a phrase or a pattern too.
//! - `path:` takes a pattern of `generated_files`, `author:` a part of a name,
//!   `on:` a branch or tag, `after:` and `before:` a day (`2026-12-10`) or an
//!   age (`3d`, `2w`), and `is:` one of `merge`, `reviewed`, `unreviewed`.
//! - A `-` before any of them means not.
//!
//! A word before a colon that is none of these is text, so `std::fs` finds
//! itself. Every term must hold; of several `path:`, `author:` or `on:`, one.

mod day;
mod matcher;
#[cfg(test)]
mod tests;

use std::fmt;
use std::ops::Range;

use day::Day;
pub use day::Now;
use matcher::{Matcher, merged};
use proofread_generated::{PathPattern, Unusable};

/// The longest word, phrase, pattern or value, counted in characters.
pub const MAX_TERM: usize = 256;

const KEYS: [&str; 9] = [
    "content", "added", "removed", "path", "author", "on", "after", "before", "is",
];

const STATES: [&str; 3] = ["merge", "reviewed", "unreviewed"];

/// Which lines of a commit's change a text is looked for in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Added,
    Removed,
}

/// Why a term is not asked of any commit. It reads on after the term as it was
/// typed: "`is:merged` takes merge, reviewed, unreviewed".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NoValue,
    NotKnown {
        takes: &'static [&'static str],
    },
    NotADay,
    /// It starts with a `/` and no `/` ends it.
    OpenPattern,
    NotAPattern(String),
    Path(Unusable),
    /// `path:!…`, which in `generated_files` keeps files open.
    Exception,
    TooLong,
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoValue => formatter.write_str("needs a value after the colon"),
            Self::NotKnown { takes } => write!(formatter, "takes {}", takes.join(", ")),
            Self::NotADay => {
                formatter.write_str("takes a day, as in 2026-12-10, or an age, as in 3d or 2w")
            }
            Self::OpenPattern => formatter.write_str(
                "starts a pattern and no / ends it; in quotes, it is looked for as written",
            ),
            Self::NotAPattern(reason) => write!(formatter, "is not a pattern: {reason}"),
            Self::Path(unusable) => unusable.fmt(formatter),
            Self::Exception => {
                formatter.write_str("starts with !; write -path: to leave files out")
            }
            Self::TooLong => formatter.write_str("is longer than 256 characters"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Merge,
    Reviewed,
    Unreviewed,
}

#[derive(Clone, Debug)]
enum Kind {
    /// `id` is set for a word that could start a commit's id.
    Text {
        matcher: Matcher,
        id: Option<String>,
    },
    Content {
        side: Option<Side>,
        matcher: Matcher,
    },
    Path(PathPattern),
    /// In lower case.
    Author(String),
    On(String),
    After(Day),
    Before(Day),
    Is(State),
    Unusable(Problem),
}

/// One word, phrase, pattern or qualifier of a query, as it was typed.
#[derive(Clone, Debug)]
pub struct Term {
    span: Range<usize>,
    is_negated: bool,
    label: &'static str,
    value: String,
    kind: Kind,
}

impl Term {
    /// Its bytes in the text the query was read from, the `-` included.
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    pub fn is_negated(&self) -> bool {
        self.is_negated
    }

    /// What it was read as: `text`, `text or id`, `phrase`, `pattern`, or the
    /// qualifier's own word.
    pub fn label(&self) -> &'static str {
        self.label
    }

    /// Without the quotes of a phrase; a pattern keeps its slashes.
    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn problem(&self) -> Option<&Problem> {
        match &self.kind {
            Kind::Unusable(problem) => Some(problem),
            _ => None,
        }
    }
}

/// What a query needs of a commit that is read without looking at its change.
#[derive(Clone, Copy, Debug)]
pub struct Commit<'a> {
    id: &'a str,
    subject: &'a str,
    body: &'a str,
    author: &'a str,
    seconds: i64,
    is_merge: bool,
    is_reviewed: bool,
}

impl<'a> Commit<'a> {
    /// `id` is the full id in lower-case hex, `seconds` when it was authored,
    /// since 1970 in UTC.
    pub fn new(
        id: &'a str,
        subject: &'a str,
        body: &'a str,
        author: &'a str,
        seconds: i64,
    ) -> Self {
        Self {
            id,
            subject,
            body,
            author,
            seconds,
            is_merge: false,
            is_reviewed: false,
        }
    }

    pub fn merge(mut self, is_merge: bool) -> Self {
        self.is_merge = is_merge;
        self
    }

    pub fn reviewed(mut self, is_reviewed: bool) -> Self {
        self.is_reviewed = is_reviewed;
        self
    }
}

/// Where a query's words are in a commit, in bytes, sorted and without overlaps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    subject: Vec<Range<usize>>,
    body: Vec<Range<usize>>,
    id: Vec<Range<usize>>,
}

impl Found {
    pub fn subject(&self) -> &[Range<usize>] {
        &self.subject
    }

    pub fn body(&self) -> &[Range<usize>] {
        &self.body
    }

    pub fn id(&self) -> &[Range<usize>] {
        &self.id
    }
}

/// A search of the history. A term with a [`Problem`] is kept for showing and
/// asked of no commit.
#[derive(Clone, Debug, Default)]
pub struct Query {
    terms: Vec<Term>,
}

impl Query {
    pub fn parse(text: &str) -> Self {
        let mut terms = Vec::new();
        let mut at = 0;
        while let Some(skipped) = text[at..].find(|character: char| !character.is_whitespace()) {
            let (term, end) = term_at(text, at + skipped);
            terms.extend(term);
            at = end;
        }
        Self { terms }
    }

    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    /// Whether no term can be asked of a commit, so that every commit matches.
    pub fn is_empty(&self) -> bool {
        self.terms.iter().all(|term| term.problem().is_some())
    }

    /// Whether the commit's own text passes: the words, `author:`, `after:`,
    /// `before:` and `is:`. `on:`, `path:` and the content terms are asked
    /// with the readers below, by whoever can read the repository.
    pub fn matches(&self, commit: &Commit<'_>, now: Now) -> Option<Found> {
        let mut found = Found::default();
        let mut wants_author = false;
        let mut has_author = false;
        for term in &self.terms {
            let holds = match &term.kind {
                Kind::Text { matcher, id } => {
                    let subject = matcher.ranges(commit.subject);
                    let body = matcher.ranges(commit.body);
                    let id = id
                        .as_deref()
                        .filter(|id| !term.is_negated && commit.id.starts_with(id));
                    let holds = !subject.is_empty() || !body.is_empty() || id.is_some();
                    if !term.is_negated {
                        found.subject.extend(subject);
                        found.body.extend(body);
                        found.id.extend(id.map(|id| 0..id.len()));
                    }
                    holds
                }
                Kind::Author(name) => {
                    let is_theirs = commit.author.to_lowercase().contains(name);
                    if term.is_negated {
                        is_theirs
                    } else {
                        wants_author = true;
                        has_author |= is_theirs;
                        continue;
                    }
                }
                Kind::After(day) => commit.seconds >= day.start(now),
                Kind::Before(day) => commit.seconds < day.start(now),
                Kind::Is(State::Merge) => commit.is_merge,
                Kind::Is(State::Reviewed) => commit.is_reviewed,
                Kind::Is(State::Unreviewed) => !commit.is_reviewed,
                Kind::Content { .. } | Kind::Path(_) | Kind::On(_) | Kind::Unusable(_) => continue,
            };
            if holds == term.is_negated {
                return None;
            }
        }
        if wants_author && !has_author {
            return None;
        }
        Some(Found {
            subject: merged(found.subject),
            body: merged(found.body),
            id: merged(found.id),
        })
    }

    /// Whether `is:reviewed` or `is:unreviewed` is asked, so that somebody has
    /// to find out which commits a review covered.
    pub fn has_reviewed(&self) -> bool {
        self.terms
            .iter()
            .any(|term| matches!(term.kind, Kind::Is(State::Reviewed | State::Unreviewed)))
    }

    /// The branches and tags of `on:`. A commit must be in one of them.
    pub fn on(&self) -> Vec<&str> {
        self.refs(false)
    }

    /// The branches and tags of `-on:`. A commit must be in none of them.
    pub fn not_on(&self) -> Vec<&str> {
        self.refs(true)
    }

    fn refs(&self, is_negated: bool) -> Vec<&str> {
        let terms = self
            .terms
            .iter()
            .filter(|term| term.is_negated == is_negated);
        terms
            .filter_map(|term| match &term.kind {
                Kind::On(name) => Some(name.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Whether the files a commit touches decide if it matches.
    pub fn has_paths(&self) -> bool {
        self.paths().next().is_some()
    }

    /// Whether a file counts: a commit matches by the files it touches that
    /// do, and only their lines are looked into. `path` has `/` between
    /// folders.
    pub fn accepts_path(&self, path: &str) -> bool {
        let mut wanted = self
            .paths()
            .filter(|(is_negated, _)| !is_negated)
            .peekable();
        let is_wanted = wanted.peek().is_none() || wanted.any(|(_, pattern)| pattern.matches(path));
        is_wanted
            && !self
                .paths()
                .any(|(is_negated, pattern)| is_negated && pattern.matches(path))
    }

    fn paths(&self) -> impl Iterator<Item = (bool, &PathPattern)> {
        self.terms.iter().filter_map(|term| match &term.kind {
            Kind::Path(pattern) => Some((term.is_negated, pattern)),
            _ => None,
        })
    }

    /// Whether a commit's change has to be read to tell if it matches.
    pub fn has_content(&self) -> bool {
        self.terms
            .iter()
            .any(|term| matches!(term.kind, Kind::Content { .. }))
    }

    /// A fresh look into one commit's change.
    pub fn content(&self) -> Content<'_> {
        let terms: Vec<ContentTerm<'_>> = self
            .terms
            .iter()
            .filter_map(|term| match &term.kind {
                Kind::Content { side, matcher } => Some(ContentTerm {
                    side: *side,
                    matcher,
                    is_negated: term.is_negated,
                    is_found: false,
                }),
                _ => None,
            })
            .collect();
        Content { terms }
    }
}

struct ContentTerm<'a> {
    side: Option<Side>,
    matcher: &'a Matcher,
    is_negated: bool,
    is_found: bool,
}

/// The content terms of a query, asked of the lines one commit adds and
/// removes. Each term must be in some line, and not all in the same one.
pub struct Content<'a> {
    terms: Vec<ContentTerm<'a>>,
}

impl Content<'_> {
    /// Where the terms are in a line of the files [`Query::accepts_path`]
    /// takes, in bytes, sorted and without overlaps.
    pub fn line(&mut self, side: Side, text: &str) -> Vec<Range<usize>> {
        let mut ranges = Vec::new();
        for term in &mut self.terms {
            if term.side.is_some_and(|only| only != side) {
                continue;
            }
            if term.is_negated {
                term.is_found |= term.matcher.is_in(text);
            } else {
                let found = term.matcher.ranges(text);
                term.is_found |= !found.is_empty();
                ranges.extend(found);
            }
        }
        merged(ranges)
    }

    /// Whether a term is in any line of a file's whole text on one side.
    /// The lines of a file whose two sides hold none change nothing here, so
    /// nobody has to work out which of them a commit added or removed.
    pub fn is_in(&self, side: Side, text: &str) -> bool {
        self.terms
            .iter()
            .filter(|term| term.side.is_none_or(|only| only == side))
            .any(|term| text.lines().any(|line| term.matcher.is_in(line)))
    }

    /// Whether the lines given so far make the commit match.
    pub fn is_found(&self) -> bool {
        self.terms
            .iter()
            .all(|term| term.is_found != term.is_negated)
    }
}

#[derive(Clone, Copy)]
enum Written<'a> {
    Plain(&'a str),
    Phrase(&'a str),
    /// Without its slashes.
    Pattern(&'a str),
}

impl Written<'_> {
    fn text(&self) -> &str {
        match self {
            Self::Plain(text) | Self::Phrase(text) | Self::Pattern(text) => text,
        }
    }
}

/// The term that starts at `start`, where no blank is, and where it ends. Two
/// quotes with nothing between them are no term.
fn term_at(text: &str, start: usize) -> (Option<Term>, usize) {
    let after_dash = text[start..].strip_prefix('-');
    let is_negated = after_dash
        .and_then(|rest| rest.chars().next())
        .is_some_and(|next| !next.is_whitespace());
    let from = start + usize::from(is_negated);
    let rest = &text[from..];
    let (label, written, len) = match qualifier(rest) {
        Some((key, value)) => {
            let takes_patterns = matches!(key, "content" | "added" | "removed");
            let (written, len) = written(value, takes_patterns);
            (key, written, key.len() + 1 + len)
        }
        None => {
            let (written, len) = written(rest, true);
            let label = match written {
                Written::Plain(word) if is_id(word) => "text or id",
                Written::Plain(_) => "text",
                Written::Phrase("") => return (None, from + len),
                Written::Phrase(_) => "phrase",
                Written::Pattern(_) => "pattern",
            };
            (label, written, len)
        }
    };
    let end = from + len;
    let kind = if written.text().chars().count() > MAX_TERM {
        Kind::Unusable(Problem::TooLong)
    } else {
        match label {
            "text" | "text or id" | "phrase" | "pattern" => {
                let id = (label == "text or id").then(|| written.text());
                matcher(&written).map_or_else(Kind::Unusable, |matcher| Kind::Text {
                    matcher,
                    id: id.map(str::to_owned),
                })
            }
            key => qualified(key, &written),
        }
    };
    // A pattern is shown with its two slashes.
    let value = match written {
        Written::Pattern(source) => &text[end - source.len() - 2..end],
        Written::Plain(value) | Written::Phrase(value) => value,
    };
    let term = Term {
        span: start..end,
        is_negated,
        label,
        value: value.to_owned(),
        kind,
    };
    (Some(term), end)
}

fn qualifier(text: &str) -> Option<(&'static str, &str)> {
    let (key, value) = text.split_once(':')?;
    let key = KEYS.iter().find(|known| **known == key)?;
    Some((key, value))
}

/// What is written at the start of `text`, and how many bytes it takes. A
/// phrase that is not closed runs to the end.
fn written(text: &str, takes_patterns: bool) -> (Written<'_>, usize) {
    if let Some(inner) = text.strip_prefix('"') {
        return match inner.find('"') {
            Some(end) => (Written::Phrase(&inner[..end]), end + 2),
            None => (Written::Phrase(inner.trim_end()), text.len()),
        };
    }
    if takes_patterns && let Some(len) = pattern_len(text) {
        return (Written::Pattern(&text[1..len - 1]), len);
    }
    let len = text.find(char::is_whitespace).unwrap_or(text.len());
    (Written::Plain(&text[..len]), len)
}

/// The bytes of a pattern at the start of `text`: a `/`, something, and the
/// first `/` with no `\` before it, which a blank or the end must follow.
fn pattern_len(text: &str) -> Option<usize> {
    let mut characters = text.strip_prefix('/')?.char_indices();
    while let Some((at, character)) = characters.next() {
        match character {
            '\\' => {
                characters.next();
            }
            '/' => {
                let end = at + 2;
                let closes = text[end..].chars().next().is_none_or(char::is_whitespace);
                return (at > 0 && closes).then_some(end);
            }
            _ => {}
        }
    }
    None
}

fn is_id(word: &str) -> bool {
    (4..=40).contains(&word.len())
        && word
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn matcher(written: &Written<'_>) -> Result<Matcher, Problem> {
    match written {
        Written::Plain(word) if word.len() > 1 && word.starts_with('/') => {
            Err(Problem::OpenPattern)
        }
        Written::Plain(text) | Written::Phrase(text) => Ok(Matcher::literal(text)),
        Written::Pattern(source) => Matcher::pattern(source).map_err(Problem::NotAPattern),
    }
}

fn qualified(key: &str, written: &Written<'_>) -> Kind {
    let value = written.text();
    if value.is_empty() {
        return Kind::Unusable(Problem::NoValue);
    }
    let unusable = Kind::Unusable;
    match key {
        "content" | "added" | "removed" => {
            let side = match key {
                "added" => Some(Side::Added),
                "removed" => Some(Side::Removed),
                _ => None,
            };
            matcher(written).map_or_else(unusable, |matcher| Kind::Content { side, matcher })
        }
        "path" if value.starts_with('!') => unusable(Problem::Exception),
        "path" => PathPattern::parse(value)
            .map_or_else(|refused| unusable(Problem::Path(refused)), Kind::Path),
        "author" => Kind::Author(value.to_lowercase()),
        "on" => Kind::On(value.to_owned()),
        "after" => Day::parse(value).map_or(unusable(Problem::NotADay), Kind::After),
        "before" => Day::parse(value).map_or(unusable(Problem::NotADay), Kind::Before),
        _ => match value {
            "merge" => Kind::Is(State::Merge),
            "reviewed" => Kind::Is(State::Reviewed),
            "unreviewed" => Kind::Is(State::Unreviewed),
            _ => unusable(Problem::NotKnown { takes: &STATES }),
        },
    }
}
