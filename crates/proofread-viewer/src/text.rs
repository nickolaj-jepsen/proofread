use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline, group_diff_ops};

use crate::Change;

/// Unchanged lines kept around a change.
const CONTEXT: usize = 3;

/// Characters of a line that are kept.
const MAX_LINE: usize = 1000;

/// After this the comparison is coarser, not given up.
const COMPARE_FOR: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextLine {
    Held {
        change: Change,
        text: String,
    },
    /// So many lines that are the same on both sides.
    Unchanged(usize),
}

/// Two texts compared line by line, without what is far from a change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextDiff {
    lines: Vec<TextLine>,
    left_out: usize,
}

impl TextDiff {
    pub fn lines(&self) -> &[TextLine] {
        &self.lines
    }

    /// How many more there are than were kept.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// Keeps `most` lines. A side that is not there has none.
    pub(crate) fn between(original: Option<&str>, modified: Option<&str>, most: usize) -> Self {
        let old: Vec<&str> = original.unwrap_or_default().lines().collect();
        let new: Vec<&str> = modified.unwrap_or_default().lines().collect();
        let deadline = Some(Instant::now() + COMPARE_FOR);
        let steps = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, deadline);
        let mut diff = Self::default();
        let mut keep = |line: TextLine| {
            if diff.lines.len() < most {
                diff.lines.push(line);
            } else {
                diff.left_out += 1;
            }
        };
        let mut seen = 0;
        for step in group_diff_ops(steps, CONTEXT).into_iter().flatten() {
            let (removed, added) = (step.old_range(), step.new_range());
            if removed.start > seen {
                keep(TextLine::Unchanged(removed.start - seen));
            }
            seen = removed.end;
            if let DiffOp::Equal { .. } = step {
                new[added]
                    .iter()
                    .for_each(|text| keep(held(Change::Same, text)));
                continue;
            }
            old[removed]
                .iter()
                .for_each(|text| keep(held(Change::Removed, text)));
            new[added]
                .iter()
                .for_each(|text| keep(held(Change::Added, text)));
        }
        if old.len() > seen {
            keep(TextLine::Unchanged(old.len() - seen));
        }
        diff
    }
}

fn held(change: Change, text: &str) -> TextLine {
    let text = text.trim_end();
    let mut kept = String::with_capacity(text.len().min(MAX_LINE));
    for (at, one) in text.chars().enumerate() {
        if at == MAX_LINE {
            kept.push('\u{2026}');
            break;
        }
        match one {
            '\t' => kept.push_str("    "),
            one if one.is_control() => kept.push(' '),
            one => kept.push(one),
        }
    }
    TextLine::Held { change, text: kept }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(original: Option<&str>, modified: Option<&str>) -> Vec<String> {
        let diff = TextDiff::between(original, modified, usize::MAX);
        let lines = diff.lines().iter().map(|line| match line {
            TextLine::Unchanged(count) => format!("({count})"),
            TextLine::Held { change, text } => {
                let sign = match change {
                    Change::Added => "+",
                    Change::Removed => "-",
                    Change::Same | Change::Changed => " ",
                };
                format!("{sign}{text}")
            }
        });
        lines.collect()
    }

    #[test]
    fn what_is_far_from_a_change_is_counted() {
        let numbered = |changed: &[usize]| -> String {
            (1..=20)
                .map(|at| match changed.contains(&at) {
                    true => format!("new {at}\n"),
                    false => format!("{at}\n"),
                })
                .collect()
        };
        assert_eq!(
            said(Some(&numbered(&[])), Some(&numbered(&[5, 15]))),
            [
                "(1)", " 2", " 3", " 4", "-5", "+new 5", " 6", " 7", " 8", "(3)", " 12", " 13",
                " 14", "-15", "+new 15", " 16", " 17", " 18", "(2)"
            ]
        );
        assert_eq!(said(Some("a\nb"), Some("a\nb\n")), ["(2)"]);
    }

    #[test]
    fn a_side_that_is_not_there_has_no_lines() {
        assert_eq!(said(None, Some("a\n\tb \u{7}c")), ["+a", "+    b  c"]);
        assert_eq!(said(Some("a\r\n"), None), ["-a"]);
        assert!(said(None, Some("")).is_empty());
    }

    #[test]
    fn a_long_line_is_cut() {
        let long = "\u{e9}".repeat(MAX_LINE + 1);
        let [line] = &said(None, Some(&long))[..] else {
            panic!("one line");
        };
        assert_eq!(line.chars().count(), 1 + MAX_LINE + 1);
        assert!(line.ends_with('\u{2026}'));
    }
}
