//! A range of commits chosen in the history: the second selection.
//!
//! The history's selection is one row, the commit on screen. A Shift-click or
//! Shift+↑/↓ adds an anchor, the row the range started from; the range runs
//! from the anchor to the selected row, its end, both included, and the
//! preview keeps showing the end. A plain click, a plain arrow or Esc leaves
//! the end alone.
//!
//! A range follows first parents only. It is reviewed from the first parent
//! of its oldest commit to its newest, so the newest's line of first parents
//! must reach the oldest; a range that ends on a merge's second side is not
//! what such a review would show, and says so. Which commits that line holds
//! is read from the history already loaded, never from the repository on this
//! thread.

use proofread_comparison::{ReviewPreset, ReviewShape};

use super::*;
use review_menu::{Action, MenuItem};

/// One row of the history, as far as the range rule needs it.
pub(super) struct RangeRow<'a> {
    pub(super) oid: &'a str,
    pub(super) short: &'a str,
    pub(super) parents: &'a [String],
}

/// A range that can be reviewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CommitRange {
    /// The full id of the newest commit: the review's head.
    pub(super) newest: String,
    /// The full id of the oldest commit.
    pub(super) oldest: String,
    /// The full id of the oldest commit's first parent: the review's base.
    pub(super) base: String,
    /// The full ids of the commits the review holds, newest first: the
    /// line of first parents and what its merges brought in, as far as the
    /// rows show them.
    pub(super) commits: Vec<String>,
    /// `oldest..newest`, shortened.
    pub(super) label: String,
}

/// The range over `span`: the history's rows from the newest end to the
/// oldest, in the list's order, where a commit's parents come after it.
pub(super) fn first_parent_range(span: &[RangeRow<'_>]) -> Result<CommitRange, String> {
    let (Some(newest), Some(oldest)) = (span.first(), span.last()) else {
        return Err("nothing is selected".to_owned());
    };
    let at: HashMap<&str, usize> = span
        .iter()
        .enumerate()
        .map(|(index, row)| (row.oid, index))
        .collect();
    fn first_parent<'a>(row: &RangeRow<'a>) -> Option<&'a str> {
        row.parents.first().map(String::as_str)
    }
    let mut index = 0;
    while index + 1 < span.len() {
        match first_parent(&span[index]).and_then(|parent| at.get(parent).copied()) {
            Some(next) if next > index => index = next,
            _ => break,
        }
    }
    if index + 1 != span.len() {
        return Err(format!(
            "{} is not on {}'s line of first parents",
            oldest.short, newest.short
        ));
    }
    let base = first_parent(oldest)
        .ok_or_else(|| format!("{} has no parent to compare with", oldest.short))?;
    // What the newest reaches among the rows: a merge on the line brings its
    // other sides into the review. A row it does not reach (another branch's
    // commit listed between) is not.
    let mut reached = vec![false; span.len()];
    reached[0] = true;
    for index in 0..span.len() {
        if !reached[index] {
            continue;
        }
        for parent in span[index].parents {
            if let Some(&at) = at.get(parent.as_str()) {
                reached[at] = true;
            }
        }
    }
    Ok(CommitRange {
        newest: newest.oid.to_owned(),
        oldest: oldest.oid.to_owned(),
        base: base.to_owned(),
        commits: span
            .iter()
            .zip(reached)
            .filter(|(_, reached)| *reached)
            .map(|(row, _)| row.oid.to_owned())
            .collect(),
        label: format!("{}..{}", oldest.short, newest.short),
    })
}

/// The range selected in the history, as its rows and what they make.
#[derive(Clone, Debug)]
pub(super) struct RangeChoice {
    /// The rows from the newest end to the oldest, by position in the list.
    pub(super) rows: std::ops::RangeInclusive<usize>,
    /// The full id of the newest end's commit.
    pub(super) newest: String,
    pub(super) range: Result<CommitRange, String>,
}

impl RangeChoice {
    /// Whether the range holds `commit`: one of the commits it would review,
    /// or, for a range that cannot be reviewed, one of its rows.
    pub(super) fn holds(&self, commit: &str, entries: &[proofread_git::HistoryEntry]) -> bool {
        match &self.range {
            Ok(range) => range.commits.iter().any(|held| held == commit),
            Err(_) => entries
                .get(self.rows.clone())
                .is_some_and(|rows| rows.iter().any(|entry| entry.oid() == commit)),
        }
    }
}

/// The item that reviews `choice`, chosen `on` a branch: the Review menu's
/// first item and the footer's button. While the branch is being read
/// (`on` is `Err`), the item waits, with why.
pub(super) fn range_item(choice: &RangeChoice, on: Result<Option<String>, String>) -> MenuItem {
    let pin = |id: &str| PinnedRevision::new(id, id);
    let (label, action) = match (&choice.range, on) {
        (Ok(range), Err(waiting)) => (
            format!(
                "Review these {} commits {}",
                range.commits.len(),
                range.label
            ),
            Err(waiting),
        ),
        (Ok(range), Ok(on)) => (
            format!(
                "Review these {} commits {}",
                range.commits.len(),
                range.label
            ),
            Ok(Action::Start(
                BranchRequest::new(
                    pin(&range.base),
                    pin(&range.newest),
                    BranchComparisonMode::MergeBase,
                )
                .with_on(on)
                .with_shape(Some(ReviewShape {
                    oldest: Some(range.oldest.clone()),
                    ..ReviewShape::new(ReviewPreset::Range)
                })),
            )),
        ),
        (Err(reason), _) => (
            format!("Review these {} commits", choice.rows.clone().count()),
            Err(reason.clone()),
        ),
    };
    MenuItem::new(ReviewPreset::Range, label, action)
}

impl Proofread {
    /// The range selected in the history, when there is one: an anchor that
    /// is not the selected row, both among the commits read.
    pub(super) fn range_choice(&self, cx: &App) -> Option<RangeChoice> {
        if self.active != Some(ActiveSource::Local) || self.follow.is_some() {
            return None;
        }
        let (anchor, end) = (self.range_anchor.as_ref()?, self.selected.as_ref()?);
        if anchor == end {
            return None;
        }
        let entries = self.local.read(cx).history_entries();
        let position = |id: &ComparisonId| {
            entries
                .iter()
                .position(|entry| &entry.comparison_id() == id)
        };
        let (from, to) = (position(anchor)?, position(end)?);
        let rows = from.min(to)..=from.max(to);
        let span: Vec<RangeRow> = entries[rows.clone()]
            .iter()
            .map(|entry| RangeRow {
                oid: entry.oid(),
                short: entry.short_oid(),
                parents: entry.parents(),
            })
            .collect();
        Some(RangeChoice {
            newest: span[0].oid.to_owned(),
            range: first_parent_range(&span),
            rows,
        })
    }

    /// The item that reviews the selected range, when there is one.
    pub(super) fn range_menu_item(&self, cx: &App) -> Option<(RangeChoice, MenuItem)> {
        let choice = self.range_choice(cx)?;
        let item = range_item(&choice, self.range_on(&choice.newest, cx));
        Some((choice, item))
    }

    /// Move the range's end one row up or down, starting a range at the
    /// selected row when there is none.
    pub(super) fn extend_range(&mut self, forward: bool, cx: &mut Context<Self>) {
        let anchor = self.range_anchor.clone().or_else(|| self.selected.clone());
        if forward {
            self.select_next_commit(cx);
        } else {
            self.select_previous_commit(cx);
        }
        self.keep_range_anchor(anchor, cx);
    }

    /// Extend the range to `id`, a Shift-clicked row.
    pub(super) fn extend_range_to(&mut self, id: ComparisonId, cx: &mut Context<Self>) {
        let anchor = self.range_anchor.clone().or_else(|| self.selected.clone());
        self.select_comparison(id, cx);
        self.keep_range_anchor(anchor, cx);
    }

    /// Keep `anchor` as the range's start after the end moved, and start
    /// reading which branches hold the newest commit, which names the review.
    fn keep_range_anchor(&mut self, anchor: Option<ComparisonId>, cx: &mut Context<Self>) {
        if self.active != Some(ActiveSource::Local) || self.follow.is_some() {
            return;
        }
        self.range_anchor = anchor.filter(|anchor| self.selected.as_ref() != Some(anchor));
        if let Some(choice) = self.range_choice(cx) {
            self.prepare_review_menu(&choice.newest, cx);
        }
        cx.notify();
    }

    /// Leave the range for its end alone. Without a range, Esc is not this
    /// list's to use.
    pub(super) fn clear_range(&mut self, cx: &mut Context<Self>) {
        if self.range_anchor.take().is_none() {
            cx.propagate();
            return;
        }
        cx.notify();
    }

    /// The footer under the history list while a range is selected: the
    /// button that reviews it, or why it cannot be reviewed.
    pub(super) fn range_footer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, item) = self.range_menu_item(cx)?;
        let theme = cx.theme();
        let reason = item.action.as_ref().err().cloned();
        let button = Button::new("proofread-range-review")
            .small()
            .outline()
            .w_full()
            .label(item.label.clone())
            .accessibility_label(item.label.clone());
        let button = match item.action {
            Ok(action) => button.on_click(cx.listener(move |this, _, window, cx| {
                this.start_menu_review(action.clone(), window, cx);
            })),
            Err(_) => button.disabled(true),
        };
        Some(
            div()
                .id("proofread-range-footer")
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(theme.border)
                .child(button)
                .when_some(reason, |this, reason| {
                    this.child(
                        div()
                            .id("proofread-range-reason")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(reason.clone())
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(reason),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows named by single letters, each with its parents.
    fn rows<'a>(rows: &'a [(&'static str, Vec<String>)]) -> Vec<RangeRow<'a>> {
        rows.iter()
            .map(|(oid, parents)| RangeRow {
                oid,
                short: oid,
                parents,
            })
            .collect()
    }

    fn parents(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_line_of_first_parents_is_reviewed_from_the_parent_of_its_oldest() {
        let span = [
            ("c", parents(&["b"])),
            ("b", parents(&["a"])),
            ("a", parents(&["root"])),
        ];
        assert_eq!(
            first_parent_range(&rows(&span)),
            Ok(CommitRange {
                newest: "c".to_owned(),
                oldest: "a".to_owned(),
                base: "root".to_owned(),
                commits: parents(&["c", "b", "a"]),
                label: "a..c".to_owned(),
            })
        );
    }

    #[test]
    fn a_merges_second_side_is_not_on_its_line_of_first_parents() {
        // m merges a (its first parent) and s; s is listed between them.
        let span = [("m", parents(&["a", "s"])), ("s", parents(&["root"]))];
        assert_eq!(
            first_parent_range(&rows(&span)),
            Err("s is not on m's line of first parents".to_owned())
        );
        // Through the merge to its first side, the side it brought in is
        // part of the review.
        let span = [
            ("m", parents(&["a", "s"])),
            ("s", parents(&["root"])),
            ("a", parents(&["root"])),
        ];
        assert_eq!(
            first_parent_range(&rows(&span)).map(|range| (range.commits, range.base)),
            Ok((parents(&["m", "s", "a"]), "root".to_owned()))
        );
    }

    #[test]
    fn a_commit_of_another_branch_listed_between_is_not_part_of_the_range() {
        let span = [
            ("b", parents(&["a"])),
            ("x", parents(&["root"])),
            ("a", parents(&["root"])),
        ];
        assert_eq!(
            first_parent_range(&rows(&span)).map(|range| range.commits),
            Ok(parents(&["b", "a"]))
        );
    }

    #[test]
    fn a_root_commit_has_no_parent_to_review_from() {
        let span = [("b", parents(&["a"])), ("a", Vec::new())];
        assert_eq!(
            first_parent_range(&rows(&span)),
            Err("a has no parent to compare with".to_owned())
        );
    }
}
