//! Blocks of lines taken out in one place of a file and put in at another.

use std::collections::HashMap;

use proofread_comparison::{ChangedLines, LineSpan, MovedLines};

use crate::{Step, whitespace::without_whitespace};

/// Fewer lines than this are as likely to be alike by chance.
const MIN_LINES: usize = 3;

/// Letters and digits the first lines of a block have between them, so that
/// closing brackets and blank lines are not taken for a block that moved.
const MIN_SUBSTANCE: usize = 20;

struct Changed {
    /// One-based, on its own side.
    line: usize,
    run: usize,
    key: String,
}

/// The moved blocks, in the order of the original side. Indentation may differ
/// between the two places. A block found more than once on either side is left
/// out, since which copy went where is a guess, and so is one that stayed in
/// the same run of changes, which is an edit in place.
pub(crate) fn moved(steps: &[Step<'_>]) -> Vec<MovedLines> {
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    let (mut old, mut new, mut run) = (0, 0, 0);
    for step in steps {
        match step {
            Step::Equal(_) => {
                old += 1;
                new += 1;
                run += 1;
            }
            Step::Delete(line) => {
                old += 1;
                removed.push(Changed {
                    line: old,
                    run,
                    key: without_whitespace(line.text),
                });
            }
            Step::Insert(line) => {
                new += 1;
                added.push(Changed {
                    line: new,
                    run,
                    key: without_whitespace(line.text),
                });
            }
        }
    }
    let starts = only_once(&added);
    let mut removed_starts: Vec<(usize, usize)> = only_once(&removed)
        .into_iter()
        .filter_map(|(block, at)| Some((at, *starts.get(&block)?)))
        .filter(|&(old, new)| removed[old].run != added[new].run)
        .collect();
    removed_starts.sort_unstable();

    let mut taken = (vec![false; removed.len()], vec![false; added.len()]);
    let mut blocks = Vec::new();
    for (old, new) in removed_starts {
        if taken.0[old] || taken.1[new] {
            continue;
        }
        let alike = |old: usize, new: usize| {
            !taken.0[old] && !taken.1[new] && removed[old].key == added[new].key
        };
        let mut before = 0;
        while before < old.min(new)
            && follows(&removed, old - before - 1)
            && follows(&added, new - before - 1)
            && alike(old - before - 1, new - before - 1)
        {
            before += 1;
        }
        let mut len = before + 1;
        let (mut old, mut new) = (old - before, new - before);
        while old + len < removed.len()
            && new + len < added.len()
            && follows(&removed, old + len - 1)
            && follows(&added, new + len - 1)
            && alike(old + len, new + len)
        {
            len += 1;
        }
        while len > 0 && removed[old].key.is_empty() {
            (old, new, len) = (old + 1, new + 1, len - 1);
        }
        while len > 0 && removed[old + len - 1].key.is_empty() {
            len -= 1;
        }
        if len < MIN_LINES {
            continue;
        }
        taken.0[old..old + len].fill(true);
        taken.1[new..new + len].fill(true);
        blocks.push(MovedLines::new(
            LineSpan::new(removed[old].line, len),
            LineSpan::new(added[new].line, len),
        ));
    }
    blocks.sort_unstable_by_key(|block| block.original().start());
    blocks
}

/// The blocks whose lines are all shown as changed on both sides.
pub(crate) fn among(moved: &[MovedLines], changes: &[ChangedLines]) -> Vec<MovedLines> {
    let holds = |span: LineSpan, block: LineSpan| {
        span.start() <= block.start() && block.start() + block.len() <= span.start() + span.len()
    };
    moved
        .iter()
        .filter(|block| {
            changes
                .iter()
                .any(|change| holds(change.original(), block.original()))
                && changes
                    .iter()
                    .any(|change| holds(change.modified(), block.modified()))
        })
        .copied()
        .collect()
}

/// Whether the line after this one is also changed and in the same run.
fn follows(lines: &[Changed], at: usize) -> bool {
    lines
        .get(at + 1)
        .is_some_and(|next| next.run == lines[at].run)
}

/// Where each block of [`MIN_LINES`] lines starts, for those found once.
fn only_once(lines: &[Changed]) -> HashMap<[&str; MIN_LINES], usize> {
    let mut found: HashMap<[&str; MIN_LINES], Option<usize>> = HashMap::new();
    for (at, block) in lines.windows(MIN_LINES).enumerate() {
        let substance: usize = block
            .iter()
            .map(|line| line.key.chars().filter(|c| c.is_alphanumeric()).count())
            .sum();
        if block[0].run != block[MIN_LINES - 1].run || substance < MIN_SUBSTANCE {
            continue;
        }
        found
            .entry(std::array::from_fn(|ix| block[ix].key.as_str()))
            .and_modify(|at| *at = None)
            .or_insert(Some(at));
    }
    found
        .into_iter()
        .filter_map(|(block, at)| Some((block, at?)))
        .collect()
}
