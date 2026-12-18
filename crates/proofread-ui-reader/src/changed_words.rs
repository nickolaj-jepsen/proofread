//! Which words changed between a removed line and the added line paired with
//! it. Whitespace is not compared: a re-indented line, or one whose spacing
//! alone changed, has no marked words, and no mark starts or ends on a space.

use std::{collections::HashMap, ops::Range};

use similar::{Algorithm, DiffTag, capture_diff_slices, get_diff_ratio};

/// A longer line is not compared, as the diff component would not.
const MAX_LINE_BYTES: usize = 1000;

/// Lines sharing less than this proportion of their words are marked as whole
/// lines only: marking nearly every word adds noise, not signal.
const MIN_SIMILARITY: f32 = 0.25;

/// A removed and an added line sharing at least this proportion of their words
/// are taken for one edited line.
const MIN_LIKENESS: f32 = 0.5;

/// A run with more pairs to choose between than this is paired in order.
const MAX_PAIRINGS: usize = 10_000;

/// Which removed line of a run each added line is an edit of, rising on both
/// sides. A line like none on the other side is left out, so a line put in
/// above an edited one does not set every line after it against the wrong one.
pub(crate) fn edited_lines(removed: &[&str], added: &[&str]) -> Vec<(usize, usize)> {
    let pairings = removed.len().saturating_mul(added.len());
    if pairings <= 1 || pairings > MAX_PAIRINGS {
        return (0..removed.len().min(added.len()))
            .map(|ix| (ix, ix))
            .collect();
    }
    let mut numbers = HashMap::new();
    let mut counted = |lines: &[&'_ str]| -> Vec<Vec<usize>> {
        lines
            .iter()
            .map(|line| {
                if line.len() > MAX_LINE_BYTES {
                    return Vec::new();
                }
                let mut found: Vec<usize> = words(line)
                    .into_iter()
                    .map(|word| {
                        let next = numbers.len();
                        *numbers.entry(line[word].to_owned()).or_insert(next)
                    })
                    .collect();
                found.sort_unstable();
                found
            })
            .collect()
    };
    let (removed, added) = (counted(removed), counted(added));

    // The best total likeness from each pair of lines to the end of the run.
    let width = added.len() + 1;
    let mut best = vec![0f32; (removed.len() + 1) * width];
    let mut alike = vec![0f32; removed.len() * added.len()];
    for old in (0..removed.len()).rev() {
        for new in (0..added.len()).rev() {
            let likeness = likeness(&removed[old], &added[new]);
            alike[old * added.len() + new] = likeness;
            let paired = if likeness >= MIN_LIKENESS {
                likeness + best[(old + 1) * width + new + 1]
            } else {
                0.
            };
            best[old * width + new] = paired
                .max(best[(old + 1) * width + new])
                .max(best[old * width + new + 1]);
        }
    }
    let mut pairs = Vec::new();
    let (mut old, mut new) = (0, 0);
    while old < removed.len() && new < added.len() {
        let likeness = alike[old * added.len() + new];
        let here = best[old * width + new];
        if likeness >= MIN_LIKENESS && here == likeness + best[(old + 1) * width + new + 1] {
            pairs.push((old, new));
            old += 1;
            new += 1;
        } else if here == best[(old + 1) * width + new] {
            old += 1;
        } else {
            new += 1;
        }
    }
    pairs
}

/// The proportion of the words of two lines, each sorted, that both have.
fn likeness(removed: &[usize], added: &[usize]) -> f32 {
    if removed.is_empty() || added.is_empty() {
        return 0.;
    }
    let (mut old, mut new, mut shared) = (0, 0, 0usize);
    while old < removed.len() && new < added.len() {
        match removed[old].cmp(&added[new]) {
            std::cmp::Ordering::Less => old += 1,
            std::cmp::Ordering::Greater => new += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                old += 1;
                new += 1;
            }
        }
    }
    (2 * shared) as f32 / (removed.len() + added.len()) as f32
}

/// Byte ranges of the changed words in each line.
pub(crate) fn changed_words(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if old.len() > MAX_LINE_BYTES || new.len() > MAX_LINE_BYTES {
        return (Vec::new(), Vec::new());
    }
    let (old_words, new_words) = (words(old), words(new));
    let old_text: Vec<&str> = old_words.iter().map(|word| &old[word.clone()]).collect();
    let new_text: Vec<&str> = new_words.iter().map(|word| &new[word.clone()]).collect();
    if old_text == new_text {
        return (Vec::new(), Vec::new());
    }
    let changes = capture_diff_slices(Algorithm::Myers, &old_text, &new_text);
    if get_diff_ratio(&changes, old_text.len(), new_text.len()) < MIN_SIMILARITY {
        return (Vec::new(), Vec::new());
    }
    let (mut old_runs, mut new_runs) = (Vec::new(), Vec::new());
    for change in &changes {
        let (tag, old_range, new_range) = change.as_tag_tuple();
        if matches!(tag, DiffTag::Delete | DiffTag::Replace) {
            for word in &old_words[old_range] {
                push_run(&mut old_runs, word.clone(), old);
            }
        }
        if matches!(tag, DiffTag::Insert | DiffTag::Replace) {
            for word in &new_words[new_range] {
                push_run(&mut new_runs, word.clone(), new);
            }
        }
    }
    (old_runs, new_runs)
}

/// A run of letters, digits and underscores is one word; any other character
/// that is not whitespace is a word of its own.
fn words(line: &str) -> Vec<Range<usize>> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut words: Vec<Range<usize>> = Vec::new();
    let mut previous_was_word = false;
    for (at, c) in line.char_indices() {
        let end = at + c.len_utf8();
        if c.is_whitespace() {
            previous_was_word = false;
        } else if is_word(c) && previous_was_word {
            if let Some(last) = words.last_mut() {
                last.end = end;
            }
        } else {
            words.push(at..end);
            previous_was_word = is_word(c);
        }
    }
    words
}

/// Changed words separated only by whitespace are marked as one run.
fn push_run(runs: &mut Vec<Range<usize>>, word: Range<usize>, line: &str) {
    if let Some(last) = runs.last_mut()
        && line[last.end..word.start].trim().is_empty()
    {
        last.end = word.end;
        return;
    }
    runs.push(word);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked<'a>(line: &'a str, runs: &[Range<usize>]) -> Vec<&'a str> {
        runs.iter().map(|run| &line[run.clone()]).collect()
    }

    #[test]
    fn a_changed_word_is_marked_on_both_sides() {
        let (old, new) = ("let total = price * count;", "let total = cost * count;");
        let (old_runs, new_runs) = changed_words(old, new);
        assert_eq!(marked(old, &old_runs), ["price"]);
        assert_eq!(marked(new, &new_runs), ["cost"]);
    }

    #[test]
    fn a_line_put_in_above_an_edited_one_does_not_shift_the_pairs_after_it() {
        assert_eq!(
            edited_lines(
                &["let total = price * count;", "print(total);"],
                &[
                    "// What the customer pays.",
                    "let total = cost * count;",
                    "print(total, currency);",
                ],
            ),
            [(0, 1), (1, 2)]
        );
    }

    #[test]
    fn a_line_like_no_other_in_its_run_is_paired_with_none() {
        assert_eq!(
            edited_lines(
                &["alpha beta gamma", "keep this line"],
                &["something else entirely", "keep that line"],
            ),
            [(1, 1)]
        );
    }

    #[test]
    fn lines_equally_alike_are_paired_in_order() {
        assert_eq!(
            edited_lines(&["call(one)", "call(two)"], &["call(three)", "call(four)"]),
            [(0, 0), (1, 1)]
        );
    }

    #[test]
    fn a_single_line_replaced_by_a_single_line_is_always_a_pair() {
        assert_eq!(edited_lines(&["alpha"], &["beta"]), [(0, 0)]);
        assert_eq!(edited_lines(&[], &["beta"]), []);
    }

    #[test]
    fn changes_in_indentation_or_spacing_mark_nothing() {
        for (old, new) in [
            ("    let count = 1;", "        let count = 1;"),
            ("    let count = 1;", "\tlet count = 1;"),
            ("f(a, b)", "f(a,  b)"),
            ("f(a, b)", "f(a, b)   "),
        ] {
            assert_eq!(
                changed_words(old, new),
                (vec![], vec![]),
                "{old:?} -> {new:?}"
            );
        }
    }

    #[test]
    fn a_mark_neither_starts_nor_ends_on_whitespace() {
        let (old, new) = ("    if count > 0 {", "    if count > 0 { return text; }  ");
        let (old_runs, new_runs) = changed_words(old, new);
        assert!(old_runs.is_empty());
        assert_eq!(marked(new, &new_runs), ["return text; }"]);
    }

    #[test]
    fn an_added_argument_is_marked_without_the_spacing_around_it() {
        let (old, new) = (
            "text.replace(\"{name}\", name).repeat(count)",
            "text.replace(\"{name}\",  name).repeat(count, 2)  ",
        );
        let (old_runs, new_runs) = changed_words(old, new);
        assert!(old_runs.is_empty());
        assert_eq!(marked(new, &new_runs), [", 2"]);
    }

    #[test]
    fn unrelated_lines_are_not_marked_word_by_word() {
        assert_eq!(
            changed_words("alpha beta", "gamma delta epsilon"),
            (vec![], vec![])
        );
    }
}
