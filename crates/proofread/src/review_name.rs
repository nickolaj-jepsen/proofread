//! What a branch review is called, and the line that says more of it.
//!
//! Every place that names a branch review goes through [`title`]: the title
//! bar, the picker, the review header and the band. A review of two named
//! branches reads "topic into main". A review started from a commit reads by
//! the commits: "a1b2c3d on agent/foo", and the detail line below it says what
//! they are. Which of these a review is comes from the kind it was started as
//! and saved with, never from what its names look like. The name is only ever
//! shown shortened: a side chosen as a commit is pinned by its full id, which
//! no one reads.

use proofread_clock::relative;
use proofread_comparison::{BranchCommit, ReviewFacts, ReviewPreset, ReviewShape};

/// What a branch review is of, as far as its name goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReviewKind<'a> {
    /// Two named branches: the feature into the target.
    Branches { feature: &'a str, target: &'a str },
    /// What a checkout has not committed, by the name its snapshot has.
    Uncommitted { name: &'a str },
    /// One commit.
    Commit { id: &'a str, on: Option<&'a str> },
    /// A commit's first parent to the tip of a branch.
    ToTip { from: &'a str, on: Option<&'a str> },
    /// The branch from where it forked, up to a commit.
    UpToHere { id: &'a str, on: Option<&'a str> },
    /// A range of commits, from the oldest to the newest.
    Range {
        oldest: &'a str,
        newest: &'a str,
        on: Option<&'a str>,
    },
    /// What a branch gained since a commit.
    Since {
        from: &'a str,
        on: Option<&'a str>,
        reviewed_on: Option<&'a str>,
    },
}

impl<'a> ReviewKind<'a> {
    /// The kind of the review pinned at `base` and `head` by these names,
    /// started as `shape` and chosen `on` a branch. A review with no saved
    /// shape is a review of two named branches.
    pub(crate) fn of(
        base: &'a str,
        head: &'a str,
        on: Option<&'a str>,
        shape: Option<&'a ReviewShape>,
    ) -> Self {
        if proofread_git::is_uncommitted_name(head) {
            return Self::Uncommitted { name: head };
        }
        let Some(shape) = shape else {
            return Self::Branches {
                feature: head,
                target: base,
            };
        };
        match shape.preset {
            ReviewPreset::Branch => Self::Branches {
                feature: head,
                target: base,
            },
            ReviewPreset::Commit => Self::Commit { id: head, on },
            ReviewPreset::ToTip => Self::ToTip { from: base, on },
            ReviewPreset::UpToHere => Self::UpToHere { id: head, on },
            ReviewPreset::Range => Self::Range {
                oldest: shape.oldest.as_deref().unwrap_or(base),
                newest: head,
                on,
            },
            ReviewPreset::Since => Self::Since {
                from: base,
                on,
                reviewed_on: shape.reviewed_on.as_deref(),
            },
        }
    }
}

/// The review's title: "topic into main"; a commit's subject; "3 commits on
/// agent/foo"; "agent/foo from a1b2c3d"; "agent/foo up to a1b2c3d"; "New on
/// agent/foo". The facts say what the commits are: while they are unread (or
/// the list was cut short) a commit reads by its id and a range by its ends.
pub(crate) fn title(kind: &ReviewKind<'_>, facts: &ReviewFacts) -> String {
    let on = |text: String, branch: &Option<&str>| match branch {
        Some(branch) => format!("{text} on {branch}"),
        None => text,
    };
    let branch_then = |branch: &Option<&str>, tail: String| match branch {
        Some(branch) => format!("{branch} {tail}"),
        None => capitalised(&tail),
    };
    match kind {
        ReviewKind::Branches { feature, target } => format!("{feature} into {target}"),
        ReviewKind::Uncommitted { name } => capitalised(name),
        ReviewKind::Commit { id, on: branch } => match facts.subject.as_deref() {
            Some(subject) if !subject.trim().is_empty() => subject.trim().to_owned(),
            _ => on(short(id), branch),
        },
        ReviewKind::ToTip { from, on: branch } => {
            branch_then(branch, format!("from {}", short(from)))
        }
        ReviewKind::UpToHere { id, on: branch } => {
            branch_then(branch, format!("up to {}", short(id)))
        }
        ReviewKind::Range {
            oldest,
            newest,
            on: branch,
        } => match facts.count {
            Some(count) => on(plural(count, "commit"), branch),
            None => on(ends(oldest, newest), branch),
        },
        ReviewKind::Since { on: branch, .. } => match branch {
            Some(branch) => format!("New on {branch}"),
            None => "New commits".to_owned(),
        },
    }
}

/// "0573456 – c6ae963": the ends of a range, joined with an en dash.
fn ends(oldest: &str, newest: &str) -> String {
    format!("{} \u{2013} {}", short(oldest), short(newest))
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// What the commits a review holds are, as far as they were read: the facts
/// the detail line is made from, taken once when the commits are read.
///
/// `commits` is newest first, and `truncated` says the list was cut short, so
/// what only the whole list knows (how many, the oldest time, the authors) is
/// left out rather than given wrongly.
pub(crate) fn facts_of(commits: &[BranchCommit], truncated: bool) -> ReviewFacts {
    let Some(newest) = commits.first() else {
        return ReviewFacts::default();
    };
    let mut facts = ReviewFacts {
        subject: Some(newest.subject().to_owned()),
        author: Some(newest.author().to_owned()),
        newest_seconds: Some(newest.authored_seconds()),
        ..ReviewFacts::default()
    };
    if !truncated && let Some(oldest) = commits.last() {
        let mut authors = commits.iter().map(BranchCommit::author).collect::<Vec<_>>();
        authors.sort_unstable();
        authors.dedup();
        facts.oldest_seconds = Some(oldest.authored_seconds());
        facts.count = Some(commits.len());
        facts.authors = Some(authors.len());
    }
    facts
}

/// The line that says more than the title, from what the review's commits are
/// and the time now. Nothing for two named branches, or while the commits are
/// not read, or when what the line needs is not known.
pub(crate) fn detail(kind: &ReviewKind<'_>, facts: &ReviewFacts, now: i64) -> Option<String> {
    match kind {
        ReviewKind::Branches { .. }
        | ReviewKind::Uncommitted { .. }
        | ReviewKind::ToTip { .. }
        | ReviewKind::UpToHere { .. } => None,
        ReviewKind::Commit { id, on } => {
            let place = match on {
                Some(branch) => format!("{} on {branch}", short(id)),
                None => short(id),
            };
            Some(format!(
                "{place} · {} · {}",
                facts.author.as_deref()?,
                relative(now, facts.newest_seconds?)
            ))
        }
        ReviewKind::Range { oldest, newest, .. } => {
            facts.count?;
            let by = match facts.authors? {
                1 => format!("by {}", facts.author.as_deref()?),
                authors => format!("by {authors} authors"),
            };
            let span = span(now, facts.oldest_seconds?, facts.newest_seconds?);
            Some(format!("{} · {by} · {span}", ends(oldest, newest)))
        }
        ReviewKind::Since { reviewed_on, .. } => {
            let commits = match facts.count {
                Some(count) => plural(count, "new commit"),
                None => "New commits".to_owned(),
            };
            Some(match reviewed_on {
                Some(date) => format!("{commits} since your review on {date}"),
                None => format!("{commits} since your review"),
            })
        }
    }
}

/// "from 12 to 2 minutes ago" when both ends share a unit, "from 3 hours to 2
/// minutes ago" when they do not, and one time ("just now") when both read
/// the same.
fn span(now: i64, from: i64, to: i64) -> String {
    let (from, to) = (relative(now, from), relative(now, to));
    // Commits made together read as one time: "just now", not "from just now
    // to just now".
    if from == to {
        return to;
    }
    fn unit(text: &str) -> Option<(&str, &str)> {
        text.strip_suffix(" ago")?.split_once(' ')
    }
    match (unit(&from), unit(&to)) {
        (Some((first, from_unit)), Some((last, to_unit))) if from_unit == to_unit => {
            format!("from {first} to {last} {to_unit} ago")
        }
        (Some(_), Some(_)) => {
            let from = from.strip_suffix(" ago").unwrap_or(&from);
            format!("from {from} to {to}")
        }
        _ => format!("from {from} to {to}"),
    }
}

fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// A pinned name as it is shown: a commit id shortened, a branch as it is.
pub(crate) fn shown(name: &str) -> String {
    if is_commit_id(name) {
        short(name)
    } else {
        name.to_owned()
    }
}

/// A revision as it is shown: the first seven characters of an id.
fn short(id: &str) -> String {
    id.chars().take(7).collect()
}

fn is_commit_id(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
    const B: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";

    fn commit(subject: &str, author: &str, seconds: i64) -> BranchCommit {
        BranchCommit::new("0".repeat(40), subject, author, seconds)
    }

    fn shape(preset: ReviewPreset) -> ReviewShape {
        ReviewShape {
            preset,
            oldest: Some(A.to_owned()),
            reviewed_on: Some("9 Dec".to_owned()),
        }
    }

    /// The title comes from the stored kind, not from what the names look like:
    /// two full ids with no kind stored are still named branches, and every
    /// kind has its own title.
    #[test]
    fn every_kind_of_review_has_its_title() {
        let on = Some("agent/foo");
        let ids = format!("{A} into {B}");
        let branch_shape = shape(ReviewPreset::Branch);
        let commit_shape = shape(ReviewPreset::Commit);
        let to_tip_shape = shape(ReviewPreset::ToTip);
        let up_shape = shape(ReviewPreset::UpToHere);
        let since_shape = shape(ReviewPreset::Since);
        let range_shape = shape(ReviewPreset::Range);
        let unread = ReviewFacts::default();
        let read = facts_of(
            &[
                commit("test(parser): cover empty input", "Claude", 9_000),
                commit("b", "Claude", 8_000),
                commit("a", "Claude", 7_000),
            ],
            false,
        );
        let titles = [
            (
                ReviewKind::of("main", "topic", None, None),
                "topic into main",
            ),
            (ReviewKind::of(B, A, on, None), &ids),
            (ReviewKind::of(B, A, on, Some(&branch_shape)), &ids),
            (
                ReviewKind::of(B, A, on, Some(&commit_shape)),
                "test(parser): cover empty input",
            ),
            (
                ReviewKind::of(B, "agent/foo", on, Some(&to_tip_shape)),
                "agent/foo from 9f8e7d6",
            ),
            (
                ReviewKind::of(B, A, on, Some(&up_shape)),
                "agent/foo up to a1b2c3d",
            ),
            (
                ReviewKind::of(B, "agent/foo", on, Some(&since_shape)),
                "New on agent/foo",
            ),
            (
                ReviewKind::of("0123456789", B, on, Some(&range_shape)),
                "3 commits on agent/foo",
            ),
        ];
        for (kind, expected) in titles {
            assert_eq!(title(&kind, &read), expected);
        }
        // Before the commits are read a commit reads by its id, and a range by
        // its two ends joined with an en dash, never "a..b".
        let unread_titles = [
            (
                ReviewKind::of(B, A, on, Some(&commit_shape)),
                "a1b2c3d on agent/foo",
            ),
            (ReviewKind::of(B, A, None, Some(&commit_shape)), "a1b2c3d"),
            (
                ReviewKind::of("0123456789", B, on, Some(&range_shape)),
                "a1b2c3d \u{2013} 9f8e7d6 on agent/foo",
            ),
            (
                ReviewKind::of("0123456789", B, None, Some(&range_shape)),
                "a1b2c3d \u{2013} 9f8e7d6",
            ),
            (
                ReviewKind::of(B, "agent/foo", None, Some(&to_tip_shape)),
                "From 9f8e7d6",
            ),
        ];
        for (kind, expected) in unread_titles {
            assert_eq!(title(&kind, &unread), expected);
        }
        // A subject of only whitespace names nothing: the id stands in.
        let blank = facts_of(&[commit("  \t ", "Claude", 9_000)], false);
        assert_eq!(
            title(&ReviewKind::of(B, A, None, Some(&commit_shape)), &blank),
            "a1b2c3d"
        );
    }

    #[test]
    fn the_detail_line_says_what_the_commits_are() {
        let now = 10_000;
        let none = ReviewFacts::default();
        let one = facts_of(&[commit("feat: add parser", "Claude", now - 300)], false);
        let commit_shape = shape(ReviewPreset::Commit);
        assert_eq!(
            detail(&ReviewKind::of(B, A, None, Some(&commit_shape)), &one, now).as_deref(),
            Some("a1b2c3d · Claude · 5 minutes ago")
        );
        let range_shape = shape(ReviewPreset::Range);
        let range = ReviewKind::of("0123456789", B, None, Some(&range_shape));
        let by_one = facts_of(
            &[
                commit("c", "Claude", now - 120),
                commit("b", "Claude", now - 400),
                commit("a", "Claude", now - 720),
            ],
            false,
        );
        assert_eq!(
            detail(&range, &by_one, now).as_deref(),
            Some("a1b2c3d \u{2013} 9f8e7d6 · by Claude · from 12 to 2 minutes ago")
        );
        let by_two = facts_of(
            &[
                commit("b", "Claude", now - 120),
                commit("a", "Ada", now - 10_000),
            ],
            false,
        );
        assert_eq!(
            detail(&range, &by_two, now).as_deref(),
            Some("a1b2c3d \u{2013} 9f8e7d6 · by 2 authors · from 2 hours to 2 minutes ago")
        );
        let since_shape = shape(ReviewPreset::Since);
        let since = ReviewKind::of(B, "agent/foo", None, Some(&since_shape));
        assert_eq!(
            detail(&since, &by_two, now).as_deref(),
            Some("2 new commits since your review on 9 Dec")
        );
        assert_eq!(
            detail(&since, &none, now).as_deref(),
            Some("New commits since your review on 9 Dec")
        );
        assert_eq!(detail(&range, &none, now), None);
        // A commit on a branch says where it is; the other two kinds are
        // named by their titles alone.
        let on_branch = ReviewKind::of(B, A, Some("agent/parser"), Some(&commit_shape));
        assert_eq!(
            detail(&on_branch, &one, now).as_deref(),
            Some("a1b2c3d on agent/parser · Claude · 5 minutes ago")
        );
        let to_tip_shape = shape(ReviewPreset::ToTip);
        let up_shape = shape(ReviewPreset::UpToHere);
        assert_eq!(
            detail(
                &ReviewKind::of(B, "x", None, Some(&to_tip_shape)),
                &by_two,
                now
            ),
            None
        );
        assert_eq!(
            detail(&ReviewKind::of(B, A, None, Some(&up_shape)), &by_two, now),
            None
        );
        assert_eq!(
            detail(&ReviewKind::of("main", "topic", None, None), &one, now),
            None
        );
    }

    /// A list that was cut short knows no count and no oldest time, and the
    /// line never prints a number it does not know.
    #[test]
    fn a_cut_short_list_prints_no_count() {
        let now = 10_000;
        let cut = facts_of(
            &[
                commit("b", "Claude", now - 120),
                commit("a", "Claude", now - 720),
            ],
            true,
        );
        assert_eq!(cut.count, None);
        let range_shape = shape(ReviewPreset::Range);
        assert_eq!(
            detail(&ReviewKind::of(B, A, None, Some(&range_shape)), &cut, now),
            None
        );
        let since = shape(ReviewPreset::Since);
        assert_eq!(
            detail(&ReviewKind::of(B, "x", None, Some(&since)), &cut, now).as_deref(),
            Some("New commits since your review on 9 Dec")
        );
    }

    /// Both ends of a span in one unit say it once; in two they say both; a
    /// span from a moment ago stays readable.
    #[test]
    fn a_span_says_a_shared_unit_once() {
        assert_eq!(
            span(10_000, 10_000 - 720, 10_000 - 120),
            "from 12 to 2 minutes ago"
        );
        assert_eq!(
            span(100_000, 100_000 - 10_800, 100_000 - 120),
            "from 3 hours to 2 minutes ago"
        );
        assert_eq!(
            span(100_000, 100_000 - 3_600, 100_000 - 10),
            "from 1 hour ago to just now"
        );
        assert_eq!(span(100_000, 100_000 - 20, 100_000 - 10), "just now");
        assert_eq!(span(10_000, 10_000 - 330, 10_000 - 310), "5 minutes ago");
    }

    /// A branch that happens to be named like a 40-character hex word is
    /// shown as it is, and a commit's name shown shortened.
    #[test]
    fn a_pinned_name_is_shown_shortened_only_when_it_is_an_id() {
        assert_eq!(shown(A), "a1b2c3d");
        assert_eq!(shown("main"), "main");
    }
}
