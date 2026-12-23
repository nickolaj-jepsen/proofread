//! What was found of a name as a list: what stands before what, and what of a
//! line is shown.

use std::collections::BTreeSet;
use std::ops::Range;

use proofread_language::{Found, Source};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    InReview,
    Elsewhere,
    Tests,
}

impl Group {
    const ALL: [Self; 3] = [Self::InReview, Self::Elsewhere, Self::Tests];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::InReview => "In this review",
            Self::Elsewhere => "Elsewhere",
            Self::Tests => "Tests",
        }
    }

    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::InReview => "in-review",
            Self::Elsewhere => "elsewhere",
            Self::Tests => "tests",
        }
    }
}

/// What the review has to say of a use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InReview {
    /// Where its file stands in the review, when that changes it.
    pub(crate) file: Option<usize>,
    /// It is on a changed line.
    pub(crate) is_changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) found: Found,
    pub(crate) group: Group,
    /// As the review shows a path.
    pub(crate) file: String,
    pub(crate) is_changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Group {
        group: Group,
        count: usize,
        is_open: bool,
    },
    File {
        group: Group,
        path: String,
    },
    /// By its place in the list.
    Line(usize),
}

/// By group, then by file as the review orders them, then by line.
pub(crate) fn in_order(
    found: Vec<Found>,
    shown: impl Fn(&str) -> String,
    in_review: impl Fn(&Found) -> InReview,
) -> Vec<Listed> {
    let mut listed: Vec<_> = found
        .into_iter()
        .map(|found| {
            let standing = in_review(&found);
            let (file, is_outside) = match &found.source {
                Source::Tree(path) => (shown(path), false),
                Source::Outside { label, .. } => (label.clone(), true),
            };
            let group = if found.is_test {
                Group::Tests
            } else if standing.file.is_some() {
                Group::InReview
            } else {
                Group::Elsewhere
            };
            let place = (
                is_outside,
                // Those of the review are first among the tests too.
                standing.file.unwrap_or(usize::MAX),
                file.clone(),
                found.line,
                found.name.start,
            );
            let is_changed = standing.is_changed;
            let listed = Listed {
                found,
                group,
                file,
                is_changed,
            };
            ((group, place), listed)
        })
        .collect();
    listed.sort_by(|(a, _), (b, _)| a.cmp(b));
    listed.into_iter().map(|(_, listed)| listed).collect()
}

/// The lines under their files, for a list too short for groups.
pub(crate) fn plain_rows(listed: &[Listed]) -> Vec<Row> {
    let mut rows = Vec::new();
    add_lines(&mut rows, listed.iter().enumerate());
    rows
}

pub(crate) fn rows(listed: &[Listed], closed: &BTreeSet<Group>) -> Vec<Row> {
    let mut rows = Vec::new();
    for group in Group::ALL {
        let of_group: Vec<_> = { listed.iter().enumerate() }
            .filter(|(_, listed)| listed.group == group)
            .collect();
        if of_group.is_empty() {
            continue;
        }
        let is_open = !closed.contains(&group);
        rows.push(Row::Group {
            group,
            count: of_group.len(),
            is_open,
        });
        if is_open {
            add_lines(&mut rows, of_group);
        }
    }
    rows
}

fn add_lines<'a>(rows: &mut Vec<Row>, lines: impl IntoIterator<Item = (usize, &'a Listed)>) {
    let mut file = None;
    for (at, listed) in lines {
        if file != Some((listed.group, &listed.file)) {
            file = Some((listed.group, &listed.file));
            rows.push(Row::File {
                group: listed.group,
                path: listed.file.clone(),
            });
        }
        rows.push(Row::Line(at));
    }
}

/// How much of a line stands before its name, in characters.
const BEFORE_NAME: usize = 22;

/// Longer than any list is wide.
const MOST_SHOWN: usize = 300;

/// The part of a line to show in a narrow list, so that the name is in it, and
/// where the name is in that.
pub(crate) fn around_name(text: &str, name: &Range<usize>) -> (String, Range<usize>) {
    let is_there = name.start <= name.end && text.get(name.clone()).is_some();
    let name = if is_there { name.clone() } else { 0..0 };
    let indent = text.len() - text.trim_start().len();
    let from = indent.min(name.start);
    let before = &text[from..name.start];
    let kept = { before.char_indices().rev() }
        .nth(BEFORE_NAME - 1)
        .map_or(0, |(at, _)| at);
    let mark = if kept > 0 { "\u{2026}" } else { "" };
    let shown = &text[from + kept..];
    let start = mark.len() + name.start - from - kept;
    let line: String = mark
        .chars()
        .chain(shown.trim_end().chars())
        .take(MOST_SHOWN)
        // It is drawn as one line, whatever the file has in it.
        .map(|it| if it.is_control() { ' ' } else { it })
        .collect();
    let end = start + (name.end - name.start);
    let name = if line.get(start..end).is_some() {
        start..end
    } else {
        0..0
    };
    (line, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, line: usize, is_test: bool) -> Found {
        Found {
            source: Source::Tree(path.to_owned()),
            line,
            name: 0..3,
            text: "sum".to_owned(),
            is_test,
        }
    }

    fn outside(label: &str) -> Found {
        Found {
            source: Source::Outside {
                label: label.to_owned(),
                path: "/x".into(),
            },
            ..found("", 1, false)
        }
    }

    fn listed(uses: Vec<Found>) -> Vec<Listed> {
        in_order(
            uses,
            |path| path.to_owned(),
            |found| {
                let file = match &found.source {
                    Source::Tree(path) if path == "z.rs" => Some(0),
                    Source::Tree(path) if path == "a.rs" || path == "tests/t.rs" => Some(1),
                    _ => None,
                };
                InReview {
                    file,
                    is_changed: file.is_some() && found.line == 7,
                }
            },
        )
    }

    fn words(rows: &[Row], uses: &[Listed]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Group { group, count, .. } => format!("{} {count}", group.name()),
                Row::File { path, .. } => format!("  {path}"),
                Row::Line(at) => format!("    {}", uses[*at].found.line),
            })
            .collect()
    }

    #[test]
    fn the_uses_in_the_review_come_first_and_the_tests_last() {
        let uses = listed(vec![
            outside("serde 1.0.219/src/lib.rs"),
            found("b.rs", 2, false),
            found("tests/a.rs", 4, true),
            found("tests/t.rs", 5, true),
            found("a.rs", 9, false),
            found("a.rs", 7, false),
            found("z.rs", 3, false),
        ]);
        assert_eq!(
            words(&rows(&uses, &BTreeSet::new()), &uses),
            [
                "In this review 3",
                "  z.rs",
                "    3",
                "  a.rs",
                "    7",
                "    9",
                "Elsewhere 2",
                "  b.rs",
                "    2",
                "  serde 1.0.219/src/lib.rs",
                "    1",
                "Tests 2",
                "  tests/t.rs",
                "    5",
                "  tests/a.rs",
                "    4",
            ]
        );
        let changed: Vec<_> = uses.iter().filter(|used| used.is_changed).collect();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].found.line, 7);
    }

    #[test]
    fn a_closed_group_keeps_its_heading_and_count() {
        let uses = listed(vec![found("a.rs", 1, false), found("b.rs", 2, false)]);
        let closed = BTreeSet::from([Group::InReview]);
        assert_eq!(
            words(&rows(&uses, &closed), &uses),
            ["In this review 1", "Elsewhere 1", "  b.rs", "    2"]
        );
        assert!(rows(&[], &closed).is_empty());
        assert_eq!(
            words(&plain_rows(&uses), &uses),
            ["  a.rs", "    1", "  b.rs", "    2"]
        );
    }

    #[test]
    fn a_line_is_shown_from_where_its_name_can_be_seen() {
        let near = around_name("    let a = sum(b);", &(12..15));
        assert_eq!(near, ("let a = sum(b);".to_owned(), 8..11));
        let text = format!("{}sum(b);", "wide, ".repeat(20));
        let (line, name) = around_name(&text, &(120..123));
        assert_eq!(&line[name], "sum");
        assert!(line.starts_with('\u{2026}'), "{line}");
        assert!(line.chars().count() < 40, "{line}");
    }

    #[test]
    fn a_name_that_is_not_in_the_line_marks_nothing() {
        for (text, name) in [("ab", 1..9), ("æø", 1..2), ("", 0..0), ("   ", 1..2)] {
            let (line, name) = around_name(text, &name);
            assert!(line.get(name).is_some(), "{text:?}");
        }
        let long = "x".repeat(5_000);
        let (line, name) = around_name(&long, &(0..5_000));
        assert_eq!((line.chars().count(), name), (MOST_SHOWN, 0..0));
    }
}
