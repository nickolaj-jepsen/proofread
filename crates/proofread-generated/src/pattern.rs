use std::fmt;

/// Counted in characters.
const MAX_PATTERN: usize = 256;

/// A line of the list. Like one of a `.gitignore`, with fewer rules:
///
/// - `*` stands for any characters but `/`, and `?` for one.
/// - `**` between slashes stands for any folders, also none.
/// - With a `/` at its start or in it, it is read from the top of the
///   repository; without one it is a name in any folder.
/// - It takes in everything in a folder that it matches. With a `/` at its end
///   it matches only folders.
/// - With a `!` before it, it is an exception.
///
/// Nothing else has a meaning: no backslash and no `[`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pattern {
    is_exception: bool,
    is_from_the_top: bool,
    is_folder: bool,
    /// What stands between the `**`s: names that follow each other.
    runs: Vec<Vec<Name>>,
}

type Name = Vec<Part>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    One(char),
    Any,
    Many,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    Nothing,
    TooLong,
    Unseen,
    TwoSlashes,
    Dots,
}

impl fmt::Display for Unusable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Nothing => "names no file",
            Self::TooLong => "is longer than 256 characters",
            Self::Unseen => "holds a character that cannot be seen",
            Self::TwoSlashes => "has two / in a row",
            Self::Dots => "goes through . or .., and no file's path does",
        })
    }
}

impl Pattern {
    pub(crate) fn parse(line: &str) -> Result<Self, Unusable> {
        let line = line.trim();
        if line.chars().count() > MAX_PATTERN {
            return Err(Unusable::TooLong);
        }
        if line.chars().any(char::is_control) {
            return Err(Unusable::Unseen);
        }
        let (is_exception, rest) = match line.strip_prefix('!') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, line),
        };
        let (ends_in_slash, rest) = match rest.strip_suffix('/') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        if rest.is_empty() {
            return Err(Unusable::Nothing);
        }
        let mut is_from_the_top = rest.contains('/');
        let mut is_folder = ends_in_slash;
        let mut runs: Vec<Vec<Name>> = vec![Vec::new()];
        for (at, name) in rest
            .strip_prefix('/')
            .unwrap_or(rest)
            .split('/')
            .enumerate()
        {
            match name {
                "" => return Err(Unusable::TwoSlashes),
                "." | ".." => return Err(Unusable::Dots),
                "**" => {
                    is_from_the_top &= at > 0;
                    runs.push(Vec::new());
                }
                name => runs.last_mut().expect("there is one").push(parts(name)),
            }
        }
        // What ends in `/**` is in a folder too.
        is_folder |= runs.len() > 1 && runs.last().is_some_and(Vec::is_empty);
        Ok(Self {
            is_exception,
            is_from_the_top,
            is_folder,
            runs,
        })
    }

    pub(crate) fn is_exception(&self) -> bool {
        self.is_exception
    }

    /// The first place of each run is taken. It leaves the most for the others,
    /// and everything below what they match is taken in, so no other place has
    /// to be tried: no character of the pattern meets one of the path twice.
    pub(crate) fn matches(&self, path: &[&str]) -> bool {
        let mut from = 0;
        for (at, run) in self.runs.iter().enumerate() {
            let Some(last) = path.len().checked_sub(run.len()) else {
                return false;
            };
            let last = if at == 0 && self.is_from_the_top {
                0
            } else {
                last
            };
            let is_at = |start: &usize| {
                let names = path[*start..].iter();
                run.iter().zip(names).all(|(name, found)| is(name, found))
            };
            match (from..=last).find(is_at) {
                Some(start) => from = start + run.len(),
                None => return false,
            }
        }
        !self.is_folder || from < path.len()
    }
}

fn parts(name: &str) -> Name {
    let mut parts: Name = Vec::new();
    for part in name.chars() {
        let part = match part {
            '*' => Part::Many,
            '?' => Part::Any,
            one => Part::One(one),
        };
        if part != Part::Many || parts.last() != Some(&Part::Many) {
            parts.push(part);
        }
    }
    parts
}

/// Only what follows the last `*` is tried again further on: an earlier one
/// that took more would leave less.
fn is(name: &[Part], found: &str) -> bool {
    let (mut at, mut from) = (0, 0);
    let mut again: Option<(usize, usize)> = None;
    loop {
        #[cfg(test)]
        STEPS.with(|steps| steps.set(steps.get() + 1));
        let next = found[from..].chars().next();
        match (name.get(at), next) {
            (None, None) => return true,
            (Some(Part::Many), _) => {
                at += 1;
                if at == name.len() {
                    return true;
                }
                again = Some((at, from));
            }
            (Some(Part::Any), Some(one)) => {
                at += 1;
                from += one.len_utf8();
            }
            (Some(Part::One(wanted)), Some(one)) if *wanted == one => {
                at += 1;
                from += one.len_utf8();
            }
            // Nothing is left, and no later start leaves more.
            (Some(_), None) => return false,
            _ => {
                let Some((start, tried)) = again else {
                    return false;
                };
                let Some(one) = found[tried..].chars().next() else {
                    return false;
                };
                at = start;
                from = tried + one.len_utf8();
                again = Some((start, from));
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
