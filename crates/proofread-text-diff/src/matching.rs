//! Which lines of two long texts are the same, at a cost that follows how many
//! of them differ instead of how many there are.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};

/// Two long texts with nearly every line in another order are the one case
/// that takes longer. What is not matched by then is shown as replaced.
pub(crate) const LIMIT: Duration = Duration::from_secs(1);

/// Pairs of equal lines, as indices into each side, rising on both.
pub(crate) fn matches<T: Eq + Hash>(
    original: &[T],
    modified: &[T],
    limit: Duration,
) -> Vec<(usize, usize)> {
    let start = original
        .iter()
        .zip(modified)
        .take_while(|(old, new)| old == new)
        .count();
    let end = original[start..]
        .iter()
        .rev()
        .zip(modified[start..].iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    let (old_end, new_end) = (original.len() - end, modified.len() - end);

    // A line found on one side only matches nothing, so it is left out: two
    // files with nothing in common would otherwise be the slowest to compare.
    let mut numbers: HashMap<&T, (usize, bool)> = HashMap::new();
    for line in &original[start..old_end] {
        let next = numbers.len();
        numbers.entry(line).or_insert((next, false));
    }
    let mut new_numbers = Vec::new();
    let mut new_at = Vec::new();
    for (ix, line) in modified[start..new_end].iter().enumerate() {
        if let Some((number, on_both)) = numbers.get_mut(line) {
            *on_both = true;
            new_numbers.push(*number);
            new_at.push(start + ix);
        }
    }
    let mut old_numbers = Vec::new();
    let mut old_at = Vec::new();
    for (ix, line) in original[start..old_end].iter().enumerate() {
        if let Some((number, true)) = numbers.get(line) {
            old_numbers.push(*number);
            old_at.push(start + ix);
        }
    }

    let mut pairs: Vec<(usize, usize)> = (0..start).map(|ix| (ix, ix)).collect();
    let operations = capture_diff_slices_deadline(
        Algorithm::Myers,
        &old_numbers,
        &new_numbers,
        Some(Instant::now() + limit),
    );
    // Only the equal runs are read: the place `similar` gives an insertion or
    // a deletion on the other side can be a few lines off.
    for operation in operations {
        if operation.tag() == DiffTag::Equal {
            pairs.extend(
                operation
                    .old_range()
                    .zip(operation.new_range())
                    .map(|(old, new)| (old_at[old], new_at[new])),
            );
        }
    }
    pairs.extend((0..end).map(|ix| (old_end + ix, new_end + ix)));
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rising_and_equal<T: Eq>(original: &[T], modified: &[T], pairs: &[(usize, usize)]) {
        assert!(
            pairs
                .windows(2)
                .all(|two| two[0].0 < two[1].0 && two[0].1 < two[1].1)
        );
        assert!(
            pairs
                .iter()
                .all(|&(old, new)| original[old] == modified[new])
        );
    }

    #[test]
    fn edits_at_both_ends_of_a_long_text_leave_the_rest_matched() {
        let original: Vec<usize> = (0..20_000).collect();
        let mut modified = original.clone();
        modified[3] = 90_000;
        modified[19_996] = 90_001;
        modified.insert(10_000, 90_002);

        let pairs = matches(&original, &modified, LIMIT);

        assert_rising_and_equal(&original, &modified, &pairs);
        assert_eq!(pairs.len(), 19_998);
    }

    #[test]
    fn texts_with_nothing_in_common_match_nothing() {
        let original: Vec<usize> = (0..20_000).collect();
        let modified: Vec<usize> = (20_000..40_000).collect();
        assert!(matches(&original, &modified, LIMIT).is_empty());
    }

    #[test]
    fn running_out_of_time_keeps_the_shared_ends_and_never_a_wrong_pair() {
        let mut original: Vec<usize> = (0..3_000).collect();
        let mut modified: Vec<usize> = original.iter().rev().copied().collect();
        for side in [&mut original, &mut modified] {
            side.insert(0, 90_000);
            side.push(90_001);
        }

        let pairs = matches(&original, &modified, Duration::ZERO);

        assert_rising_and_equal(&original, &modified, &pairs);
        assert_eq!(pairs.first(), Some(&(0, 0)));
        assert_eq!(pairs.last(), Some(&(3_001, 3_001)));
    }
}
