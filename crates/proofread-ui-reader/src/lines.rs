use gpui_kit::component::diff::DiffState;
use proofread_comparison::Side;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PatchLine {
    original: Option<usize>,
    modified: Option<usize>,
    changed: bool,
    hunk: usize,
}

impl PatchLine {
    pub(crate) fn on(self, side: Side) -> Option<usize> {
        match side {
            Side::Original => self.original,
            Side::Modified => self.modified,
        }
    }

    pub(crate) fn is_changed(self) -> bool {
        self.changed
    }

    pub(crate) fn spot(self) -> Option<Spot> {
        match (self.modified, self.original) {
            (Some(line), _) => Some(Spot {
                side: Side::Modified,
                line,
            }),
            (None, Some(line)) => Some(Spot {
                side: Side::Original,
                line,
            }),
            (None, None) => None,
        }
    }
}

/// One line the selection can be on: a side and a one-based number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spot {
    pub side: Side,
    pub line: usize,
}

/// The diff component has no public way to move the selected line (its own
/// keyboard selection is private, cannot step onto a removed line and stops at
/// the end of a file), so Proofread keeps its own list of a patch's lines.
pub(crate) fn patch_lines(patch: &str) -> Arc<[PatchLine]> {
    let mut lines = Vec::new();
    let mut original = 0usize;
    let mut modified = 0usize;
    let mut in_hunk = false;
    let mut hunk = 0;
    for text in patch.lines() {
        if let Some(header) = text.strip_prefix("@@ -") {
            let Some((first_original, first_modified)) = hunk_starts(header) else {
                in_hunk = false;
                continue;
            };
            original = first_original;
            modified = first_modified;
            in_hunk = true;
            hunk += 1;
            continue;
        }
        if !in_hunk {
            continue;
        }
        match text.chars().next() {
            Some('\\') => {}
            Some('-') => {
                lines.push(PatchLine {
                    original: Some(original),
                    modified: None,
                    changed: true,
                    hunk,
                });
                original += 1;
            }
            Some('+') => {
                lines.push(PatchLine {
                    original: None,
                    modified: Some(modified),
                    changed: true,
                    hunk,
                });
                modified += 1;
            }
            // An unchanged line, or one a tool trimmed down to nothing.
            Some(' ') | None => {
                lines.push(PatchLine {
                    original: Some(original),
                    modified: Some(modified),
                    changed: false,
                    hunk,
                });
                original += 1;
                modified += 1;
            }
            Some(_) => in_hunk = false,
        }
    }
    lines.into()
}

/// The first line on each side of the hunk this line heads.
pub(crate) fn hunk_header(line: &str) -> Option<(usize, usize)> {
    hunk_starts(line.strip_prefix("@@ -")?)
}

fn hunk_starts(header: &str) -> Option<(usize, usize)> {
    let ranges = header.split(" @@").next()?;
    let (original, modified) = ranges.split_once(" +")?;
    let start = |range: &str| range.split(',').next()?.parse::<usize>().ok();
    Some((start(original)?, start(modified)?))
}

/// How the diff folds a hunk's unchanged lines: the lines of context it keeps
/// around each change, `None` for every line, and the shortest run it folds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Folding {
    pub context: Option<usize>,
    pub min_folded: usize,
}

impl Folding {
    pub(crate) fn of(diff: &DiffState) -> Self {
        Self {
            context: diff.context_lines(),
            min_folded: diff.min_collapsed_lines(),
        }
    }
}

/// Which lines the diff shows before anything is expanded. The Kit keeps its
/// folds to itself, so this follows the rule it folds by: a hunk's unchanged
/// lines further than `context` from any change in it are folded, unless the
/// run they make is shorter than `min_folded`.
pub(crate) fn shown(lines: &[PatchLine], folding: Folding) -> Vec<bool> {
    let Some(context) = folding.context else {
        return vec![true; lines.len()];
    };
    let mut shown: Vec<bool> = lines.iter().map(|line| line.changed).collect();
    let mut start = 0;
    while start < lines.len() {
        let hunk = lines[start].hunk;
        let end = lines[start..]
            .iter()
            .position(|line| line.hunk != hunk)
            .map_or(lines.len(), |len| start + len);
        let mut since = None;
        for ix in start..end {
            since = if lines[ix].changed {
                Some(0)
            } else {
                since.map(|n: usize| n + 1)
            };
            shown[ix] |= since.is_some_and(|n| n <= context);
        }
        let mut until = None;
        for ix in (start..end).rev() {
            until = if lines[ix].changed {
                Some(0)
            } else {
                until.map(|n: usize| n + 1)
            };
            shown[ix] |= until.is_some_and(|n| n <= context);
        }
        let mut ix = start;
        while ix < end {
            if shown[ix] {
                ix += 1;
                continue;
            }
            let run = ix;
            while ix < end && !shown[ix] {
                ix += 1;
            }
            if ix - run < folding.min_folded {
                shown[run..ix].fill(true);
            }
        }
        start = end;
    }
    shown
}

fn index_of(lines: &[PatchLine], from: Spot) -> Option<usize> {
    lines
        .iter()
        .position(|line| line.on(from.side) == Some(from.line))
}

/// Moves over the lines the diff shows. A line it folds by default is only
/// selected once it has been expanded; from there the step is to the line
/// beside it, which the same expansion most likely showed.
pub(crate) fn step(lines: &[PatchLine], shown: &[bool], from: Spot, delta: isize) -> Option<Spot> {
    let mut index = index_of(lines, from)?;
    let is_shown = |ix: usize| shown.get(ix).copied().unwrap_or(true);
    if !is_shown(index) {
        return lines.get(index.checked_add_signed(delta)?)?.spot();
    }
    for _ in 0..delta.unsigned_abs() {
        index = loop {
            index = index.checked_add_signed(delta.signum())?;
            lines.get(index)?;
            if is_shown(index) {
                break index;
            }
        };
    }
    lines.get(index)?.spot()
}

pub(crate) fn first(lines: &[PatchLine], shown: &[bool]) -> Option<Spot> {
    let index = (0..lines.len()).find(|&ix| shown.get(ix).copied().unwrap_or(true))?;
    lines[index].spot()
}

pub(crate) fn last(lines: &[PatchLine], shown: &[bool]) -> Option<Spot> {
    let index = (0..lines.len()).rfind(|&ix| shown.get(ix).copied().unwrap_or(true))?;
    lines[index].spot()
}

/// The line on show that is closest to this one, which may be itself. A patch
/// that ends before the line has the last ones on show closest.
pub(crate) fn nearest_shown(lines: &[PatchLine], shown: &[bool], from: Spot) -> Option<Spot> {
    let on_show = (0..lines.len()).filter(|&ix| shown.get(ix).copied().unwrap_or(true));
    let Some(index) = index_of(lines, from) else {
        return on_show
            .filter_map(|ix| Some((lines[ix].on(from.side)?, ix)))
            .min_by_key(|(line, _)| line.abs_diff(from.line))
            .and_then(|(_, ix)| lines[ix].spot());
    };
    if shown.get(index).copied().unwrap_or(true) {
        return Some(from);
    }
    let nearest = on_show.min_by_key(|ix| ix.abs_diff(index))?;
    lines[nearest].spot()
}

/// The number on the new side of the line at `index`, or of the one closest to
/// it that has one. Of two as close it is the one below: what replaces a line
/// stands under it.
fn nearest_modified(lines: &[PatchLine], index: usize) -> Option<usize> {
    let on_new = |(at, line): (usize, &PatchLine)| Some((at, line.modified?));
    { lines.iter().enumerate().filter_map(on_new) }
        .min_by_key(|(at, _)| (at.abs_diff(index), *at < index))
        .map(|(_, line)| line)
}

/// Where this line is in the new version of the file.
pub(crate) fn on_new_side(lines: &[PatchLine], at: Spot) -> Option<usize> {
    match at.side {
        Side::Modified => Some(at.line),
        Side::Original => nearest_modified(lines, index_of(lines, at)?),
    }
}

/// Where the first change is from `top` on, or the first of all when there is
/// none below it.
pub(crate) fn change_from(lines: &[PatchLine], top: Option<Spot>) -> Option<usize> {
    let top = top.and_then(|top| index_of(lines, top)).unwrap_or(0);
    let mut changed = (0..lines.len()).filter(|index| lines[*index].changed);
    let first = { changed.clone() }.find(|index| *index >= top);
    nearest_modified(lines, first.or_else(|| changed.next())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_the_old_side_is_the_nearest_of_the_new_one() {
        // a, -b, -c, +C, d, -e
        let lines = patch_lines("@@ -1,5 +1,3 @@\n a\n-b\n-c\n+C\n d\n-e\n");
        let old = |line| on_new_side(&lines, spot(Side::Original, line));
        assert_eq!([1, 2, 3, 4, 5].map(old), [1, 1, 2, 3, 3].map(Some));
        assert_eq!(old(9), None);
        assert_eq!(on_new_side(&lines, spot(Side::Modified, 2)), Some(2));
        let gone = patch_lines("@@ -1,1 +0,0 @@\n-a\n");
        assert_eq!(on_new_side(&gone, spot(Side::Original, 1)), None);
    }

    #[test]
    fn the_first_change_is_sought_from_the_top_of_the_view() {
        let lines = patch_lines(PATCH);
        let from = |line| change_from(&lines, Some(spot(Side::Modified, line)));
        assert_eq!(change_from(&lines, None), Some(2), "what replaces it");
        assert_eq!([1, 2, 3, 11, 12].map(from), [2, 2, 11, 11, 2].map(Some));
        assert_eq!(change_from(&[], None), None);
    }

    const PATCH: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,4 +1,4 @@\n a\n-b\n+B\n c\n d\n\
                         @@ -10,2 +10,3 @@\n x\n+y\n z\n\\ No newline at end of file\n";

    fn spot(side: Side, line: usize) -> Spot {
        Spot { side, line }
    }

    #[test]
    fn a_line_a_shorter_patch_ends_before_is_closest_to_its_last_one() {
        let lines = patch_lines(PATCH);
        let mut shown = vec![true; lines.len()];
        let nearest =
            |shown: &[bool], line| nearest_shown(&lines, shown, spot(Side::Modified, line));
        assert_eq!(nearest(&shown, 40), Some(spot(Side::Modified, 12)));
        shown[7] = false;
        assert_eq!(nearest(&shown, 40), Some(spot(Side::Modified, 11)));
        assert_eq!(
            nearest(&shown, 7),
            Some(spot(Side::Modified, 4)),
            "between two hunks"
        );
    }

    #[test]
    fn a_patch_is_read_as_the_lines_the_diff_draws() {
        let lines = patch_lines(PATCH);
        let seen: Vec<Option<Spot>> = lines.iter().map(|line| line.spot()).collect();
        assert_eq!(
            seen,
            vec![
                Some(spot(Side::Modified, 1)),
                Some(spot(Side::Original, 2)),
                Some(spot(Side::Modified, 2)),
                Some(spot(Side::Modified, 3)),
                Some(spot(Side::Modified, 4)),
                Some(spot(Side::Modified, 10)),
                Some(spot(Side::Modified, 11)),
                Some(spot(Side::Modified, 12)),
            ]
        );
        assert_eq!(
            lines[2].on(Side::Original),
            None,
            "an added line has no original"
        );
        assert_eq!(
            lines[3].on(Side::Original),
            Some(3),
            "an unchanged line is on both sides"
        );
    }

    #[test]
    fn plain_steps_walk_through_removed_lines_too() {
        let lines = patch_lines(PATCH);
        let down = |from: Spot| step(&lines, &[], from, 1);
        assert_eq!(down(spot(Side::Modified, 1)), Some(spot(Side::Original, 2)));
        assert_eq!(
            down(spot(Side::Original, 2)),
            Some(spot(Side::Modified, 2)),
            "after the removed line, the line that replaced it"
        );
        assert_eq!(
            down(spot(Side::Modified, 4)),
            Some(spot(Side::Modified, 10)),
            "from one hunk to the next"
        );
        assert_eq!(down(spot(Side::Modified, 12)), None, "the patch ends");
        assert_eq!(
            step(&lines, &[], spot(Side::Modified, 3), -1),
            Some(spot(Side::Modified, 2))
        );
        assert_eq!(step(&lines, &[], spot(Side::Modified, 1), -1), None);
        assert_eq!(
            step(&lines, &[], spot(Side::Modified, 99), 1),
            None,
            "not a line of it"
        );
    }

    #[test]
    fn a_line_of_either_side_is_found_by_its_own_number() {
        let lines = patch_lines(PATCH);
        assert_eq!(
            step(&lines, &[], spot(Side::Original, 3), 1),
            Some(spot(Side::Modified, 4))
        );
        assert_eq!(first(&lines, &[]), Some(spot(Side::Modified, 1)));
        assert_eq!(last(&lines, &[]), Some(spot(Side::Modified, 12)));
    }

    #[test]
    fn a_patch_with_no_hunk_has_no_lines() {
        let lines = patch_lines("diff --git a/f b/g\nrename from f\nrename to g\n");
        assert!(lines.is_empty());
        assert_eq!(first(&lines, &[]), None);
    }

    #[test]
    fn a_file_created_or_emptied_counts_its_lines_from_one() {
        let created = patch_lines("--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n");
        assert_eq!(first(&created, &[]), Some(spot(Side::Modified, 1)));
        assert_eq!(last(&created, &[]), Some(spot(Side::Modified, 2)));
        let emptied = patch_lines("--- a/f\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n");
        assert_eq!(last(&emptied, &[]), Some(spot(Side::Original, 2)));
    }

    const FOLDING: Folding = Folding {
        context: Some(3),
        min_folded: 2,
    };

    /// A file of `count` lines with the `changed` ones replaced, as one hunk.
    fn whole_file(changed: &[usize], count: usize) -> String {
        let mut patch = format!("--- a/f\n+++ b/f\n@@ -1,{count} +1,{count} @@\n");
        for line in 1..=count {
            if changed.contains(&line) {
                patch.push_str(&format!("-old {line}\n+new {line}\n"));
            } else {
                patch.push_str(&format!(" line {line}\n"));
            }
        }
        patch
    }

    fn shown_lines(patch: &str, folding: Folding) -> Vec<usize> {
        let lines = patch_lines(patch);
        shown(&lines, folding)
            .into_iter()
            .zip(lines.iter())
            .filter(|(shown, _)| *shown)
            .filter_map(|(_, line)| line.on(Side::Modified))
            .collect()
    }

    #[test]
    fn the_nearest_line_on_show_stands_in_for_a_folded_one() {
        let folding = Folding {
            context: Some(3),
            min_folded: 2,
        };
        let lines = patch_lines(&whole_file(&[5, 25], 30));
        let shown = shown(&lines, folding);
        let nearest = |line| nearest_shown(&lines, &shown, spot(Side::Modified, line));
        assert_eq!(nearest(6), Some(spot(Side::Modified, 6)));
        assert_eq!(nearest(10), Some(spot(Side::Modified, 8)));
        assert_eq!(nearest(20), Some(spot(Side::Modified, 22)));
        assert_eq!(
            nearest_shown(&lines, &vec![false; lines.len()], spot(Side::Modified, 10)),
            None
        );
    }

    #[test]
    fn a_whole_file_hunk_shows_three_lines_around_each_change() {
        assert_eq!(
            shown_lines(&whole_file(&[10], 20), FOLDING),
            vec![7, 8, 9, 10, 11, 12, 13]
        );
    }

    #[test]
    fn a_gap_too_short_to_fold_is_shown() {
        assert_eq!(
            shown_lines(&whole_file(&[3, 11], 20), FOLDING),
            (1..=14).collect::<Vec<_>>(),
            "line 7, between the context of both changes, is too short to fold"
        );
        let shown = shown_lines(&whole_file(&[3, 14], 20), FOLDING);
        assert!(!shown.contains(&8) && shown.contains(&6) && shown.contains(&11));
    }

    #[test]
    fn with_no_context_every_line_is_shown() {
        let folding = Folding {
            context: None,
            min_folded: 2,
        };
        assert_eq!(
            shown_lines(&whole_file(&[10], 20), folding),
            (1..=20).collect::<Vec<_>>()
        );
    }

    #[test]
    fn steps_pass_over_folded_lines_to_the_next_shown_one() {
        let lines = patch_lines(&whole_file(&[5, 15], 20));
        let shown = shown(&lines, FOLDING);
        assert_eq!(
            step(&lines, &shown, spot(Side::Modified, 8), 1),
            Some(spot(Side::Modified, 12)),
            "9–11 are folded"
        );
        assert_eq!(
            step(&lines, &shown, spot(Side::Modified, 12), -1),
            Some(spot(Side::Modified, 8))
        );
        assert_eq!(
            first(&lines, &shown),
            Some(spot(Side::Modified, 1)),
            "line 1 alone is too short to fold"
        );
        assert_eq!(last(&lines, &shown), Some(spot(Side::Modified, 18)));
    }

    #[test]
    fn from_an_expanded_line_a_step_goes_to_the_line_beside_it() {
        let lines = patch_lines(&whole_file(&[5, 15], 20));
        let shown = shown(&lines, FOLDING);
        assert_eq!(
            step(&lines, &shown, spot(Side::Modified, 10), 1),
            Some(spot(Side::Modified, 11))
        );
        assert_eq!(
            step(&lines, &shown, spot(Side::Modified, 9), -1),
            Some(spot(Side::Modified, 8))
        );
    }
}
