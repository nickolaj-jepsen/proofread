//! The lines of a file's patch, in the order the diff draws them, and how the
//! selected line moves through them.
//!
//! The diff component has no public way to move the selected line (its own
//! keyboard selection is private, cannot step onto a removed line and stops at
//! the end of a file), so Proofread keeps its own list of a patch's lines and
//! asks the diff only to select the line it chose.

use std::sync::Arc;

use proofread_review::Side;

/// One line of a patch body: where it is on each side. An unchanged line is on
/// both sides, a removed one on the original side only, an added one on the
/// modified side only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PatchLine {
    original: Option<usize>,
    modified: Option<usize>,
}

impl PatchLine {
    /// The line's number on `side`, when it has one there.
    pub(crate) fn on(self, side: Side) -> Option<usize> {
        match side {
            Side::Original => self.original,
            Side::Modified => self.modified,
        }
    }

    /// Where a selection on this line sits: an unchanged line is read on the
    /// modified side, a removed line on the original side.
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
    pub(crate) side: Side,
    pub(crate) line: usize,
}

/// The lines of a unified patch body, in order. A line that says "no newline at
/// end of file" is not a line.
pub(crate) fn patch_lines(patch: &str) -> Arc<[PatchLine]> {
    let mut lines = Vec::new();
    let mut original = 0usize;
    let mut modified = 0usize;
    let mut in_hunk = false;
    for text in patch.lines() {
        if let Some(header) = text.strip_prefix("@@ -") {
            let Some((first_original, first_modified)) = hunk_starts(header) else {
                in_hunk = false;
                continue;
            };
            original = first_original;
            modified = first_modified;
            in_hunk = true;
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
                });
                original += 1;
            }
            Some('+') => {
                lines.push(PatchLine {
                    original: None,
                    modified: Some(modified),
                });
                modified += 1;
            }
            // An unchanged line, or one a tool trimmed down to nothing.
            Some(' ') | None => {
                lines.push(PatchLine {
                    original: Some(original),
                    modified: Some(modified),
                });
                original += 1;
                modified += 1;
            }
            // Anything else is not the body of this hunk.
            Some(_) => in_hunk = false,
        }
    }
    lines.into()
}

/// Where each side of a hunk starts, from what follows `@@ -` in its header.
fn hunk_starts(header: &str) -> Option<(usize, usize)> {
    let ranges = header.split(" @@").next()?;
    let (original, modified) = ranges.split_once(" +")?;
    let start = |range: &str| range.split(',').next()?.parse::<usize>().ok();
    Some((start(original)?, start(modified)?))
}

/// Where the line `from` is among `lines`.
fn index_of(lines: &[PatchLine], from: Spot) -> Option<usize> {
    lines
        .iter()
        .position(|line| line.on(from.side) == Some(from.line))
}

/// The line `delta` lines after (or before) `from`, or `None` where the patch
/// ends or `from` is not in it.
pub(crate) fn step(lines: &[PatchLine], from: Spot, delta: isize) -> Option<Spot> {
    let index = index_of(lines, from)?.checked_add_signed(delta)?;
    lines.get(index)?.spot()
}

/// The first line of the patch, if it has any.
pub(crate) fn first(lines: &[PatchLine]) -> Option<Spot> {
    lines.first().and_then(|line| line.spot())
}

/// The last line of the patch, if it has any.
pub(crate) fn last(lines: &[PatchLine]) -> Option<Spot> {
    lines.last().and_then(|line| line.spot())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,4 +1,4 @@\n a\n-b\n+B\n c\n d\n\
                         @@ -10,2 +10,3 @@\n x\n+y\n z\n\\ No newline at end of file\n";

    fn spot(side: Side, line: usize) -> Spot {
        Spot { side, line }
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
        let down = |from: Spot| step(&lines, from, 1);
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
            step(&lines, spot(Side::Modified, 3), -1),
            Some(spot(Side::Modified, 2))
        );
        assert_eq!(step(&lines, spot(Side::Modified, 1), -1), None);
        assert_eq!(
            step(&lines, spot(Side::Modified, 99), 1),
            None,
            "not a line of it"
        );
    }

    #[test]
    fn a_line_of_either_side_is_found_by_its_own_number() {
        let lines = patch_lines(PATCH);
        // The unchanged third line is line 3 on the original side as well.
        assert_eq!(
            step(&lines, spot(Side::Original, 3), 1),
            Some(spot(Side::Modified, 4))
        );
        assert_eq!(first(&lines), Some(spot(Side::Modified, 1)));
        assert_eq!(last(&lines), Some(spot(Side::Modified, 12)));
    }

    #[test]
    fn a_patch_with_no_hunk_has_no_lines() {
        let lines = patch_lines("diff --git a/f b/g\nrename from f\nrename to g\n");
        assert!(lines.is_empty());
        assert_eq!(first(&lines), None);
    }

    #[test]
    fn a_file_created_or_emptied_counts_its_lines_from_one() {
        let created = patch_lines("--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n");
        assert_eq!(first(&created), Some(spot(Side::Modified, 1)));
        assert_eq!(last(&created), Some(spot(Side::Modified, 2)));
        let emptied = patch_lines("--- a/f\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n");
        assert_eq!(last(&emptied), Some(spot(Side::Original, 2)));
    }
}
