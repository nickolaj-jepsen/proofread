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

/// The first and the last line of what lies between two lines of the patch, on
/// the one side that has every line of it. When neither side does, only the
/// lines that are on the side of the lower of the two.
pub(crate) fn run_between(lines: &[PatchLine], one: Spot, other: Spot) -> Option<(Spot, Spot)> {
    if one.side == other.side {
        let (first, last) = (one.line.min(other.line), one.line.max(other.line));
        let on = |line| Spot {
            side: one.side,
            line,
        };
        return Some((on(first), on(last)));
    }
    let (from, to) = (index_of(lines, one)?, index_of(lines, other)?);
    let lower = if from <= to { other } else { one };
    let between = &lines[from.min(to)..=from.max(to)];
    let side = [Side::Modified, Side::Original]
        .into_iter()
        .find(|side| between.iter().all(|line| line.on(*side).is_some()))
        .unwrap_or(lower.side);
    let mut held = between
        .iter()
        .filter_map(|line| line.on(side))
        .map(|line| Spot { side, line });
    let first = held.next()?;
    Some((first, held.next_back().unwrap_or(first)))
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

/// The line on `side` closest to the one at `index`, which may be itself. Of two
/// as close it is the one below: what replaces a line stands under it.
fn nearest_on(lines: &[PatchLine], index: usize, side: Side) -> Option<Spot> {
    let on_side = |(at, line): (usize, &PatchLine)| Some((at, line.on(side)?));
    { lines.iter().enumerate().filter_map(on_side) }
        .min_by_key(|(at, _)| (at.abs_diff(index), *at < index))
        .map(|(_, line)| Spot { side, line })
}

/// Where the line at `index` is in the new version of the file, or in the old
/// one when nothing of the new one is left.
fn in_newest(lines: &[PatchLine], index: usize) -> Option<Spot> {
    nearest_on(lines, index, Side::Modified).or_else(|| nearest_on(lines, index, Side::Original))
}

pub(crate) fn newest_of(lines: &[PatchLine], at: Spot) -> Option<Spot> {
    match at.side {
        Side::Modified => Some(at),
        Side::Original => in_newest(lines, index_of(lines, at)?),
    }
}

/// The row each line is drawn in. Side by side an added line stands in the row
/// of the removed one that it replaces.
pub(crate) fn rows(lines: &[PatchLine], is_split: bool) -> Vec<usize> {
    if !is_split {
        return (0..lines.len()).collect();
    }
    // The row the run of changes starts in, and how many lines of it each side
    // has so far.
    let (mut start, mut removed, mut added) = (0, 0, 0);
    let mut hunk = None;
    let mut row_of = |line: &PatchLine| {
        let goes_on = line.changed && hunk == Some(line.hunk);
        if !goes_on || line.modified.is_none() && added > 0 {
            start += removed.max(added);
            (removed, added) = (0, 0);
        }
        hunk = Some(line.hunk);
        let in_run = match (line.original, line.modified) {
            (Some(_), Some(_)) => {
                start += 1;
                return start - 1;
            }
            (_, None) => &mut removed,
            (None, _) => &mut added,
        };
        *in_run += 1;
        start + *in_run - 1
    };
    lines.iter().map(&mut row_of).collect()
}

/// The row at the top of the view, of what the diff names as the top line of
/// each side. For a side that no row in view has, that is its last line above
/// the view.
pub(crate) fn top_row(
    lines: &[PatchLine],
    shown: &[bool],
    rows: &[usize],
    tops: [Option<Spot>; 2],
) -> Option<usize> {
    let found = tops.map(|top| index_of(lines, top?));
    let (first, second) = match found {
        [Some(a), Some(b)] if rows[b] < rows[a] => (b, a),
        [Some(a), Some(b)] => (a, b),
        [one, other] => return one.or(other).map(|index| rows[index]),
    };
    // What is named second is the first in view on its side, so a line of that
    // side between the two is above the view, and the first one with it.
    let only = match (lines[second].original, lines[second].modified) {
        (Some(_), Some(_)) => return Some(rows[first]),
        (_, None) => Side::Original,
        (None, _) => Side::Modified,
    };
    let is_above = (0..lines.len()).any(|index| {
        shown.get(index).copied().unwrap_or(true)
            && (rows[first]..rows[second]).contains(&rows[index])
            && lines[index].on(only).is_some()
    });
    Some(rows[if is_above { second } else { first }])
}

/// The row `count` rows on show below this one, or the last.
pub(crate) fn rows_below(shown: &[bool], rows: &[usize], from: usize, count: usize) -> usize {
    let is_shown = |index: &usize| shown.get(*index).copied().unwrap_or(true);
    let below = (0..rows.len()).filter(is_shown).map(|index| rows[index]);
    let below: std::collections::BTreeSet<usize> = below.filter(|row| *row > from).collect();
    below.into_iter().take(count).next_back().unwrap_or(from)
}

/// Where the first change is from this row on, or the first of all when there
/// is none below it. Of removed lines it is what replaces them, if anything.
pub(crate) fn change_from(lines: &[PatchLine], rows: &[usize], top: usize) -> Option<Spot> {
    let changed = (0..lines.len()).filter(|index| lines[*index].changed);
    let first = changed.min_by_key(|index| (rows[*index] < top, rows[*index], *index))?;
    let hunk = lines[first].hunk;
    let mut run = { lines[first..].iter() }.take_while(|line| line.changed && line.hunk == hunk);
    let replacing = run.find_map(|line| line.modified).map(|line| Spot {
        side: Side::Modified,
        line,
    });
    replacing.or_else(|| in_newest(lines, first))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_the_old_side_is_the_nearest_of_the_new_one() {
        // a, -b, -c, +C, d, -e
        let lines = patch_lines("@@ -1,5 +1,3 @@\n a\n-b\n-c\n+C\n d\n-e\n");
        let old = |line| newest_of(&lines, spot(Side::Original, line));
        let new = |line| Some(spot(Side::Modified, line));
        assert_eq!([1, 2, 3, 4, 5].map(old), [1, 1, 2, 3, 3].map(new));
        assert_eq!(old(9), None);
        assert_eq!(newest_of(&lines, spot(Side::Modified, 2)), new(2));
        let gone = patch_lines("@@ -1,2 +0,0 @@\n-a\n-b\n");
        let last = spot(Side::Original, 2);
        assert_eq!(newest_of(&gone, last), Some(last));
        assert_eq!(
            change_from(&gone, &rows(&gone, false), 0),
            Some(spot(Side::Original, 1))
        );
    }

    #[test]
    fn a_run_is_on_the_one_side_that_has_all_of_it() {
        // a, -b, -c, +C, d, -e
        let lines = patch_lines("@@ -1,5 +1,3 @@\n a\n-b\n-c\n+C\n d\n-e\n");
        let old = |line| spot(Side::Original, line);
        let new = |line| spot(Side::Modified, line);
        for (one, other, expected) in [
            (new(3), new(1), Some((new(1), new(3)))),
            (new(1), old(3), Some((old(1), old(3)))),
            (old(3), new(2), Some((new(2), new(2)))),
            (new(2), old(2), Some((new(2), new(2)))),
            (old(2), new(3), Some((new(2), new(3)))),
            (new(1), old(5), Some((old(1), old(5)))),
            (new(9), old(5), None),
        ] {
            assert_eq!(
                run_between(&lines, one, other),
                expected,
                "{one:?} {other:?}"
            );
        }
    }

    #[test]
    fn the_first_change_is_sought_from_the_top_of_the_view() {
        let lines = patch_lines(PATCH);
        let rows = rows(&lines, false);
        let from = |row| change_from(&lines, &rows, row).map(|spot| spot.line);
        // The removed line is in row 1, and what replaces it in row 2.
        assert_eq!([0, 1, 2, 3, 6, 7].map(from), [2, 2, 2, 11, 11, 2].map(Some));
        assert_eq!(change_from(&[], &[], 0), None);
        let several = patch_lines("@@ -1,5 +1,4 @@\n a\n-b\n-c\n+B\n d\n-e\n");
        let from = |row| change_from(&several, &super::rows(&several, false), row);
        let new = |line| Some(spot(Side::Modified, line));
        assert_eq!(from(0), new(2), "what replaces both, not the line above");
        assert_eq!(from(4), new(3), "nothing replaces the last");
    }

    /// Names the top lines as the diff does, for the view that starts at each
    /// row and is `height` rows high.
    fn tops_named(
        lines: &[PatchLine],
        rows: &[usize],
        top: usize,
        height: usize,
    ) -> [Option<Spot>; 2] {
        [Side::Modified, Side::Original].map(|side| {
            let on_side = |index: &usize| lines[*index].on(side).is_some();
            let mut all: Vec<usize> = (0..lines.len()).filter(on_side).collect();
            all.sort_by_key(|index| rows[*index]);
            let in_view = all
                .iter()
                .find(|it| (top..top + height).contains(&rows[**it]));
            let above = all.iter().rfind(|it| rows[**it] < top);
            let line = lines[*in_view.or(above)?].on(side)?;
            Some(Spot { side, line })
        })
    }

    #[test]
    fn the_top_of_the_view_is_found_among_the_top_lines_of_both_sides() {
        // Long runs on either side, and one that replaces a shorter one.
        let patch = "@@ -1,12 +1,12 @@\n a\n-b\n-b\n-b\n-b\n-b\n c\n+d\n+d\n+d\n+d\n e\n\
                     -f\n-f\n-f\n+F\n g\n-h\n+H\n+H\n+H\n i\n";
        let lines = patch_lines(patch);
        let shown = vec![true; lines.len()];
        for is_split in [false, true] {
            let rows = rows(&lines, is_split);
            let last = rows.iter().max().copied().expect("rows");
            for height in 1..6 {
                for top in 0..=last {
                    let named = tops_named(&lines, &rows, top, height);
                    let found = top_row(&lines, &shown, &rows, named).expect("a row");
                    // While nothing of the old side is in view below it, the
                    // first line that replaces another is named with the last of
                    // those, whether that one is in view or just above it.
                    let is_changed =
                        |row| (0..lines.len()).any(|ix| rows[ix] == row && lines[ix].changed);
                    let is_replaced = found + 1 == top && is_changed(found) && is_changed(top);
                    assert!(
                        found == top || is_replaced,
                        "split: {is_split}, {height} rows from {top}: {found}, {named:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn side_by_side_a_line_stands_beside_what_it_replaces() {
        let lines = patch_lines("@@ -1,4 +1,4 @@\n a\n-b\n-c\n+B\n d\n-e\n+E\n+F\n");
        assert_eq!(rows(&lines, true), [0, 1, 2, 1, 3, 4, 4, 5]);
        assert_eq!(rows(&lines, false), [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn folded_rows_are_not_counted() {
        let shown = [true, true, false, false, true];
        let rows = [0, 1, 2, 3, 4];
        assert_eq!(
            [0, 1, 2, 9].map(|count| rows_below(&shown, &rows, 0, count)),
            [0, 1, 4, 4]
        );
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
