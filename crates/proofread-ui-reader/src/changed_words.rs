//! Which words changed between a removed line and the added line paired with
//! it. Whitespace is not compared: a re-indented line, or one whose spacing
//! alone changed, has no marked words, and no mark starts or ends on a space.

use std::ops::Range;

use similar::{Algorithm, DiffTag, capture_diff_slices, get_diff_ratio};

/// A longer line is not compared, as the diff component would not.
const MAX_LINE_BYTES: usize = 1000;

/// Lines sharing less than this proportion of their words are marked as whole
/// lines only: marking nearly every word adds noise, not signal.
const MIN_SIMILARITY: f32 = 0.25;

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
