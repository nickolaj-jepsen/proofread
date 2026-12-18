//! Lines that differ only in their whitespace, and the same steps with those
//! lines kept instead of replaced.

use crate::{Line, Step, matching, steps_between};

/// The line as it is compared without its whitespace. A space between two
/// words stays, as `return x` is not `returnx`.
pub(crate) fn without_whitespace(line: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut key = String::with_capacity(line.len());
    let mut spaced = false;
    for c in line.chars() {
        if c.is_whitespace() {
            spaced = true;
            continue;
        }
        if spaced && is_word(c) && key.chars().next_back().is_some_and(is_word) {
            key.push(' ');
        }
        spaced = false;
        key.push(c);
    }
    key
}

/// The steps with each line kept that differs from its other side in nothing
/// but whitespace, worded as the modified side has it, over the same lines as
/// the exact `steps`. `None` when that keeps no more lines than they do.
///
/// The lines are matched anew instead of inside each change: an exact match of
/// a bracket or a blank line can part a block from where it was indented to.
pub(crate) fn hidden<'a>(
    original: &[Line<'a>],
    modified: &[Line<'a>],
    steps: &[Step<'_>],
) -> Option<Vec<Step<'a>>> {
    let count = |counted: fn(&Step<'_>) -> bool| steps.iter().filter(|step| counted(step)).count();
    let removed = count(|step| matches!(step, Step::Delete(_)));
    let added = count(|step| matches!(step, Step::Insert(_)));
    if removed == 0 || added == 0 {
        return None;
    }
    let kept = steps.len() - removed - added;
    let (original, modified) = (&original[..kept + removed], &modified[..kept + added]);
    let keys = |lines: &[Line<'_>]| -> Vec<(String, bool)> {
        lines
            .iter()
            .map(|line| (without_whitespace(line.text), line.terminated))
            .collect()
    };
    let pairs = matching::matches(&keys(original), &keys(modified), matching::LIMIT);
    (pairs.len() > kept).then(|| steps_between(original, modified, &pairs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whitespace_that_parts_no_words_is_left_out() {
        for (one, other) in [
            ("    let a = 1;", "\tlet a=1;  "),
            ("f(a, b)", "f( a,b )"),
            ("end\r", "end"),
            ("   ", ""),
        ] {
            assert_eq!(without_whitespace(one), without_whitespace(other));
        }
        assert_ne!(
            without_whitespace("return x"),
            without_whitespace("returnx")
        );
    }
}
