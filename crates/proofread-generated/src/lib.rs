//! Which files nobody wrote by hand, told by their paths alone: a file's content
//! is never looked at, and nothing a branch says of its own files counts.

mod known;
mod pattern;

use std::fmt;
use std::sync::LazyLock;

use known::KNOWN;
use pattern::Pattern;
pub use pattern::Unusable;

/// More than somebody would write, and few enough to try on every file.
pub const MAX_LINES: usize = 500;

static BUILT_IN: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let patterns = KNOWN.iter().map(|known| Pattern::parse(known));
    patterns
        .map(|known| known.expect("a known name is a pattern"))
        .collect()
});

/// What counts as generated: the built-in names, and after them the reviewer's
/// own lines. The last line that matches a file decides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Generated {
    own: Vec<Pattern>,
}

impl Generated {
    /// A line that cannot be used says nothing; [`check`] tells which.
    pub fn with(lines: &[String]) -> Self {
        let lines = lines.iter().take(MAX_LINES).filter(|line| says(line));
        Self {
            own: lines.filter_map(|line| Pattern::parse(line).ok()).collect(),
        }
    }

    /// `path` is the file's path in the repository, with `/` between folders.
    pub fn includes(&self, path: &str) -> bool {
        let names: Vec<&str> = path.split('/').collect();
        let mut from_the_last = self.own.iter().rev().chain(BUILT_IN.iter().rev());
        from_the_last
            .find(|pattern| pattern.matches(&names))
            .is_some_and(|pattern| !pattern.is_exception())
    }
}

/// One line of the list as a pattern of its own, for telling files by their
/// paths elsewhere, as a search does. A `!` before it means nothing here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathPattern(Pattern);

impl PathPattern {
    pub fn parse(line: &str) -> Result<Self, Unusable> {
        Pattern::parse(line).map(Self)
    }

    /// `path` is the file's path in the repository, with `/` between folders.
    pub fn matches(&self, path: &str) -> bool {
        let names: Vec<&str> = path.split('/').collect();
        self.0.matches(&names)
    }
}

/// A line that is empty or a note says nothing.
fn says(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && !line.starts_with('#')
}

/// How many of the lines are patterns.
pub fn patterns(lines: &[String]) -> usize {
    lines.iter().filter(|line| says(line)).count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Counted from 1.
    Line(usize, Unusable),
    TooMany,
}

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Line(line, why) => write!(formatter, "Line {line} {why}."),
            Self::TooMany => write!(formatter, "There are more than {MAX_LINES} lines."),
        }
    }
}

/// The first line that cannot be used.
pub fn check(lines: &[String]) -> Result<(), Refused> {
    if lines.len() > MAX_LINES {
        return Err(Refused::TooMany);
    }
    let said = lines.iter().enumerate().filter(|(_, line)| says(line));
    for (at, line) in said {
        Pattern::parse(line).map_err(|why| Refused::Line(at + 1, why))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
