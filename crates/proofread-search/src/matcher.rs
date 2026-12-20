use std::ops::Range;

use regex::{Regex, RegexBuilder};

/// Finds one word, phrase or pattern in a text. Written in lower case it finds
/// any case; with a capital in it, only that case.
#[derive(Clone, Debug)]
pub(crate) struct Matcher(Regex);

impl Matcher {
    /// `text` is short: [`crate::MAX_TERM`] bounds it, so it always compiles.
    pub(crate) fn literal(text: &str) -> Self {
        Self::build(&regex::escape(text), has_capital(text))
            .expect("a short escaped text is a pattern")
    }

    /// The error says why, in a few words.
    pub(crate) fn pattern(source: &str) -> Result<Self, String> {
        Self::build(source, has_capital(&without_escapes(source)))
    }

    fn build(source: &str, is_exact: bool) -> Result<Self, String> {
        RegexBuilder::new(source)
            .case_insensitive(!is_exact)
            .build()
            .map(Self)
            .map_err(|error| reason(&error))
    }

    /// Where it is found, left to right and without overlaps. A pattern that
    /// matches nothing at a place, as `x*` does, is not found there.
    pub(crate) fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        self.0
            .find_iter(text)
            .filter(|found| !found.is_empty())
            .map(|found| found.range())
            .collect()
    }

    pub(crate) fn is_in(&self, text: &str) -> bool {
        self.0.find_iter(text).any(|found| !found.is_empty())
    }
}

fn has_capital(text: &str) -> bool {
    text.chars().any(char::is_uppercase)
}

/// `\S` and `\W` are not capitals somebody typed to ask for a case.
fn without_escapes(source: &str) -> String {
    let mut kept = String::with_capacity(source.len());
    let mut characters = source.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            characters.next();
        } else {
            kept.push(character);
        }
    }
    kept
}

/// The parser's last line names the fault; the lines before it draw the pattern.
fn reason(error: &regex::Error) -> String {
    match error {
        regex::Error::Syntax(text) => {
            let line = text.lines().last().unwrap_or_default().trim();
            line.strip_prefix("error: ").unwrap_or(line).to_owned()
        }
        _ => "it is too large".to_owned(),
    }
}

/// Sorted, with ranges that touch or overlap made one.
pub(crate) fn merged(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}
