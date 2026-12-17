//! A range of commits chosen in the history: the second selection.
//!
//! The history's selection is one row, the commit on screen. A Shift-click or
//! Shift+↑/↓ adds an anchor, the row the range started from; the range runs
//! from the anchor to the selected row, its end, both included. While a
//! range is chosen the main area sums it up in place of the end's header,
//! with the button that reviews it, and shows the diff that review opens in
//! place of the end's own; Enter in the list does the same. A plain click, a
//! plain arrow or Esc leaves the end alone.
//!
//! A range follows first parents only. It is reviewed from the first parent
//! of its oldest commit to its newest, so the newest's line of first parents
//! must reach the oldest; a range that ends on a merge's second side is not
//! what such a review would show, and says so in terms of its rows, tinting
//! only the rows on the newest's line and offering to select the merge's
//! line instead. Which commits that line holds is read from the history
//! already loaded, never from the repository on this thread.

use gpui_kit::ElementId;
use gpui_kit::component::Icon;
use proofread_comparison::{BranchCommit, ReviewPreset, ReviewShape};
use proofread_git::HistoryEntry;

use super::*;
use review_menu::{Action, MenuItem};

/// The most commit lines the range's summary lists before it counts the rest.
const SUMMARY_LINES: usize = 8;
/// The most characters of a commit's subject a reason quotes.
const QUOTED_SUBJECT: usize = 48;

/// One row of the history, as far as the range rule needs it.
pub(super) struct RangeRow<'a> {
    pub(super) oid: &'a str,
    pub(super) short: &'a str,
    pub(super) subject: &'a str,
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
}

impl CommitRange {
    /// The comparison the range is reviewed with: from the oldest commit's
    /// first parent to the newest, both pinned by full id. It is also the
    /// diff the main area shows under the range's summary.
    pub(super) fn request(&self) -> BranchRequest {
        let pin = |id: &str| PinnedRevision::new(id, id);
        BranchRequest::new(
            pin(&self.base),
            pin(&self.newest),
            BranchComparisonMode::MergeBase,
        )
    }
}

/// Why the rows chosen cannot be reviewed as one range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RangeProblem {
    /// What is wrong, short: the summary's title.
    pub(super) title: String,
    /// Why, in terms of the rows.
    pub(super) reason: String,
    /// The full ids of the rows on the newest row's line of first parents,
    /// newest first: the rows a review from the newest could hold.
    pub(super) line: Vec<String>,
    /// Whether the oldest row came in through a merge on that line, so
    /// selecting the merge's line instead would hold it.
    pub(super) through_merge: bool,
}

/// "“Add the parser” (a1b2c3d)": a row as a reason names it, its subject
/// shortened, since it comes from the repository.
fn quoted(row: &RangeRow<'_>) -> String {
    let subject = row.subject.lines().next().unwrap_or_default().trim();
    let subject = if subject.chars().count() > QUOTED_SUBJECT {
        let cut: String = subject.chars().take(QUOTED_SUBJECT - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        subject.to_owned()
    };
    if subject.is_empty() {
        row.short.to_owned()
    } else {
        format!("\u{201c}{subject}\u{201d} ({})", row.short)
    }
}

/// The range over `span`: the history's rows from the newest end to the
/// oldest, in the list's order, where a commit's parents come after it.
pub(super) fn first_parent_range(span: &[RangeRow<'_>]) -> Result<CommitRange, RangeProblem> {
    let (Some(newest), Some(oldest)) = (span.first(), span.last()) else {
        return Err(RangeProblem {
            title: "Nothing is selected".to_owned(),
            reason: "Nothing is selected.".to_owned(),
            line: Vec::new(),
            through_merge: false,
        });
    };
    let at: HashMap<&str, usize> = span
        .iter()
        .enumerate()
        .map(|(index, row)| (row.oid, index))
        .collect();
    fn first_parent<'a>(row: &RangeRow<'a>) -> Option<&'a str> {
        row.parents.first().map(String::as_str)
    }
    let mut line = vec![0];
    while let Some(&index) = line.last() {
        match first_parent(&span[index]).and_then(|parent| at.get(parent).copied()) {
            Some(next) if next > index => line.push(next),
            _ => break,
        }
    }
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
    let line_ids = || {
        line.iter()
            .map(|&index| span[index].oid.to_owned())
            .collect::<Vec<_>>()
    };
    if line.last() != Some(&(span.len() - 1)) {
        let rows = span.len();
        let title = format!("These {rows} rows are not one line of history");
        let merge = line
            .iter()
            .map(|&index| &span[index])
            .find(|row| row.parents.len() > 1);
        return Err(match merge {
            Some(merge) if reached[span.len() - 1] => RangeProblem {
                title,
                reason: format!(
                    "{} came in through the merge {}, not along its line. Select the \
                     merge\u{2019}s line to review what it brought in, or only rows on one \
                     side of it.",
                    quoted(oldest),
                    merge.short,
                ),
                line: line_ids(),
                through_merge: true,
            },
            _ => RangeProblem {
                title,
                reason: format!(
                    "{} is not in the history of {}. Select only rows of one branch.",
                    quoted(oldest),
                    quoted(newest),
                ),
                line: line_ids(),
                through_merge: false,
            },
        });
    }
    let Some(base) = first_parent(oldest) else {
        return Err(RangeProblem {
            title: "The first commit has nothing before it".to_owned(),
            reason: format!(
                "{} is the repository\u{2019}s first commit, so there is nothing to compare it \
                 with. Select it alone to see what it adds.",
                quoted(oldest)
            ),
            line: line_ids(),
            through_merge: false,
        });
    };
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
    })
}

/// The range selected in the history, as its rows and what they make.
#[derive(Clone, Debug)]
pub(super) struct RangeChoice {
    /// The rows from the newest end to the oldest, by position in the list.
    pub(super) rows: std::ops::RangeInclusive<usize>,
    /// The full id of the newest end's commit.
    pub(super) newest: String,
    pub(super) range: Result<CommitRange, RangeProblem>,
    /// For a range that came in through a merge: the row the merge's line
    /// would end on (see [`merge_line_end`]).
    pub(super) line_end: Option<ComparisonId>,
}

impl RangeChoice {
    /// Whether the range holds `commit`: one of the commits it would review,
    /// or, for a range that cannot be reviewed, one of its rows.
    pub(super) fn holds(&self, commit: &str, entries: &[HistoryEntry]) -> bool {
        match &self.range {
            Ok(range) => range.commits.iter().any(|held| held == commit),
            Err(_) => entries
                .get(self.rows.clone())
                .is_some_and(|rows| rows.iter().any(|entry| entry.oid() == commit)),
        }
    }

    /// Whether `commit`'s row shows the range's tint: a commit the range
    /// would review, or, for a range that cannot be reviewed, a row on the
    /// newest's line of first parents, the rows a review from there holds.
    pub(super) fn tints(&self, commit: &str) -> bool {
        match &self.range {
            Ok(range) => range.commits.iter().any(|held| held == commit),
            Err(problem) => problem.line.iter().any(|held| held == commit),
        }
    }

    /// How many rows the selection is: the commits a range would review, or
    /// every row chosen.
    pub(super) fn selected(&self) -> usize {
        match &self.range {
            Ok(range) => range.commits.len(),
            Err(_) => self.rows.clone().count(),
        }
    }
}

/// The item that reviews `choice`, chosen `on` a branch: the Review menu's
/// first item and the summary's button. While the branch is being read
/// (`on` is `Err`), the item waits, with why.
pub(super) fn range_item(choice: &RangeChoice, on: Result<Option<String>, String>) -> MenuItem {
    let label = format!("Review {} commits", choice.selected());
    let action = match (&choice.range, on) {
        (Ok(_), Err(waiting)) => Err(waiting),
        (Ok(range), Ok(on)) => Ok(Action::Start(range.request().with_on(on).with_shape(Some(
            ReviewShape {
                oldest: Some(range.oldest.clone()),
                ..ReviewShape::new(ReviewPreset::Range)
            },
        )))),
        (Err(problem), _) => Err(problem.reason.clone()),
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
                subject: entry.subject(),
                parents: entry.parents(),
            })
            .collect();
        let range = first_parent_range(&span);
        let line_end = match &range {
            Err(problem) if problem.through_merge => merge_line_end(entries, &rows),
            _ => None,
        };
        Some(RangeChoice {
            newest: span[0].oid.to_owned(),
            range,
            rows,
            line_end,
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
        // A range is of commits: uncommitted changes start none.
        self.range_anchor = anchor.filter(|anchor| {
            self.selected.as_ref() != Some(anchor)
                && self.local.read(cx).dirty_checkout(anchor).is_none()
        });
        if let Some(choice) = self.range_choice(cx) {
            self.prepare_review_menu(&choice.newest, cx);
        }
        self.sync_range_diff(cx);
        cx.notify();
    }

    /// The diff the main area should show under the range's summary: the
    /// range's own review, when the rows selected make one.
    pub(super) fn range_diff_request(&self, cx: &App) -> Option<BranchRequest> {
        self.range_choice(cx)?
            .range
            .ok()
            .map(|range| range.request())
    }

    /// Show under the range's summary the diff its review opens; once the
    /// range is left, or its rows make none, show the commit it ends on.
    pub(super) fn sync_range_diff(&mut self, cx: &mut Context<Self>) {
        let wanted = self.range_diff_request(cx);
        if wanted == self.range_diff {
            return;
        }
        let Some(request) = wanted else {
            // The range's comparison is no longer wanted: stop its read rather
            // than let a result for it arrive after the range is gone. The
            // workspace would drop it anyway; cancelling keeps from preparing a
            // diff for nobody.
            if self.range_diff.take().is_some() && self.review.branch.is_none() {
                self.local.update(cx, |local, _| local.cancel_branch());
            }
            if let Some(selected) = self.selected.clone() {
                self.show_local_at(selected, ComparisonBase::FirstParent, cx);
            }
            return;
        };
        let id = request.comparison_id();
        self.range_diff = Some(request.clone());
        self.detail
            .update(cx, |detail, cx| detail.begin_comparison(&id, cx));
        let started = self.local.update(cx, |local, cx| {
            local.request_branch(request, self.visit, cx)
        });
        if let Err(problem) = started {
            self.detail
                .update(cx, |detail, cx| detail.show_problem(problem, cx));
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
        self.sync_range_diff(cx);
        cx.notify();
    }

    /// Move the range's oldest end down the merge's line of first parents,
    /// so the range holds what the merge brought in: the fix a range that
    /// came in through a merge offers. The end on screen stays where it is
    /// unless it was the oldest.
    pub(super) fn select_merge_line(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.range_choice(cx) else {
            return;
        };
        let Some(line_end) = choice.line_end else {
            return;
        };
        let entries = self.local.read(cx).history_entries();
        let oldest_is_selected = self.selected.as_ref().is_some_and(|selected| {
            entries
                .get(*choice.rows.end())
                .map(HistoryEntry::comparison_id)
                .as_ref()
                == Some(selected)
        });
        if oldest_is_selected {
            self.extend_range_to(line_end, cx);
        } else {
            self.keep_range_anchor(Some(line_end), cx);
        }
    }

    /// Enter in the history: review the range when one is selected and can
    /// be, or else open the selected commit's Review menu.
    pub(super) fn review_range_or_open_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, item)) = self.range_menu_item(cx) {
            if let Ok(action) = item.action {
                self.start_menu_review(action, window, cx);
            }
            return;
        }
        self.open_review_menu(window, cx);
    }

    /// The main area's header while a range is selected: what the review
    /// would be called and hold, with the button that starts it; or, for
    /// rows that are not one line of history, why, in a warning tone, with
    /// the fix.
    pub(super) fn range_summary(
        &self,
        choice: &RangeChoice,
        item: MenuItem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let band = div()
            .id("proofread-range-summary")
            .role(Role::Group)
            .test_support()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border);
        let range = match &choice.range {
            Ok(range) => range,
            Err(problem) => {
                let look = proofread_theme::look(cx);
                return band
                    .aria_label(problem.title.clone())
                    .bg(look.warning_fill)
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                Icon::new(IconName::CircleAlert)
                                    .small()
                                    .flex_shrink_0()
                                    .text_color(look.warning_text),
                            )
                            .child(
                                div()
                                    .id("proofread-range-title")
                                    .role(Role::Heading)
                                    .test_support()
                                    .aria_label(problem.title.clone())
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(look.warning_text)
                                    .child(problem.title.clone()),
                            )
                            .when(choice.line_end.is_some(), |this| {
                                this.child(
                                    Button::new("proofread-range-fix")
                                        .small()
                                        .outline()
                                        .flex_shrink_0()
                                        .label("Select the merge\u{2019}s line")
                                        .tooltip(
                                            "Select down the merge\u{2019}s own line, so the \
                                             range holds what the merge brought in",
                                        )
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.select_merge_line(cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("proofread-range-reason")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(problem.reason.clone())
                            .whitespace_normal()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.foreground)
                            .child(problem.reason.clone()),
                    )
                    .into_any_element();
            }
        };
        let entries = self.local.read(cx).history_entries();
        let commits: Vec<&HistoryEntry> = range
            .commits
            .iter()
            .filter_map(|id| entries.iter().find(|entry| entry.oid() == id))
            .collect();
        let facts = crate::review_name::facts_of(
            &commits
                .iter()
                .map(|entry| {
                    BranchCommit::new(
                        entry.oid(),
                        entry.subject(),
                        entry.author(),
                        entry.authored_seconds(),
                    )
                })
                .collect::<Vec<_>>(),
            false,
        );
        let on = self.range_on(&range.newest, cx).ok().flatten();
        let kind = crate::review_name::ReviewKind::Range {
            oldest: &range.oldest,
            newest: &range.newest,
            on: on.as_deref(),
        };
        let title = crate::review_name::title(&kind, &facts);
        let detail = crate::review_name::detail(&kind, &facts, proofread_clock::Clock::now(cx));
        let waiting = item.action.as_ref().err().cloned();
        let button = Button::new("proofread-range-review")
            .small()
            .primary()
            .flex_shrink_0()
            .label(item.label.clone())
            .accessibility_label(item.label.clone());
        let button = match item.action {
            Ok(action) => button.on_click(cx.listener(move |this, _, window, cx| {
                this.start_menu_review(action.clone(), window, cx);
            })),
            Err(_) => button.disabled(true),
        };
        let more = commits.len().saturating_sub(SUMMARY_LINES);
        // The totals count the diff under the summary once it is the
        // range's, never the commit the selection ends on.
        let totals = {
            let detail = self.detail.read(cx);
            detail
                .shows_comparison(&range.request().comparison_id())
                .then(|| detail.change_totals())
                .flatten()
        };
        band.aria_label(title.clone())
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id("proofread-range-title")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label(title.clone())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_base()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(title),
                    )
                    .when_some(waiting, |this, waiting| {
                        this.child(
                            div()
                                .id("proofread-range-reason")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(waiting.clone())
                                .flex_shrink_0()
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(waiting),
                        )
                    })
                    .child(button),
            )
            .when_some(detail, |this, detail| {
                this.child(
                    div()
                        .id("proofread-range-detail")
                        .test_support()
                        .aria_label(detail.clone())
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
            })
            .child(
                div()
                    .id("proofread-range-commits")
                    .role(Role::List)
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .pt_1()
                    .children(commits.iter().take(SUMMARY_LINES).map(|entry| {
                        div()
                            .id(ElementId::Name(
                                format!("proofread-range-commit-{}", entry.short_oid()).into(),
                            ))
                            .role(Role::ListItem)
                            .test_support()
                            .aria_label(format!("{} {}", entry.short_oid(), entry.subject()))
                            .flex()
                            .gap_2()
                            .min_w_0()
                            .text_size(proofread_theme::SMALL)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(entry.short_oid().to_owned()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.foreground)
                                    .child(entry.subject().to_owned()),
                            )
                    }))
                    .when(more > 0, |this| {
                        this.child(
                            div()
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(format!("and {more} more")),
                        )
                    }),
            )
            .when_some(totals, |this, totals| {
                this.child(
                    div()
                        .id("proofread-range-totals")
                        .role(Role::Group)
                        .test_support()
                        .aria_label(totals.sentence())
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap_1()
                        .pt_1()
                        .text_size(proofread_theme::SMALL)
                        .child(
                            div()
                                .text_color(theme.success)
                                .child(format!("+{}", totals.added)),
                        )
                        .child(
                            div()
                                .text_color(theme.danger)
                                .child(format!("\u{2212}{}", totals.removed)),
                        )
                        .child(div().text_color(theme.muted_foreground).child(format!(
                            "\u{b7} {} file{}",
                            totals.files,
                            if totals.files == 1 { "" } else { "s" }
                        ))),
                )
            })
            .into_any_element()
    }

    /// The status line under the history list while a range is selected:
    /// how many rows it is and the key that leaves it.
    pub(super) fn range_footer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let choice = self.range_choice(cx)?;
        let theme = cx.theme();
        let status = match proofread_keys::key_text(&crate::ClearRange, cx) {
            Some(key) => format!("{} selected \u{b7} {key} clears", choice.selected()),
            None => format!("{} selected", choice.selected()),
        };
        Some(
            div()
                .id("proofread-range-footer")
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .id("proofread-range-status")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(status.clone())
                        .truncate()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(status),
                )
                .into_any_element(),
        )
    }
}

/// Where the merge's line ends for the rows `rows` of `entries`: the first
/// row on the newest row's line of first parents at or below the oldest row
/// that has a parent to compare with; or, where the line reaches no such row
/// in the history read, the deepest row on it that has one.
fn merge_line_end(
    entries: &[HistoryEntry],
    rows: &std::ops::RangeInclusive<usize>,
) -> Option<ComparisonId> {
    let at: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.oid(), index))
        .collect();
    let mut index = *rows.start();
    let mut deepest = None;
    loop {
        let entry = &entries[index];
        if index > *rows.start() && !entry.parents().is_empty() {
            if index >= *rows.end() {
                return Some(entry.comparison_id());
            }
            deepest = Some(index);
        }
        let Some(next) = entry
            .parents()
            .first()
            .and_then(|parent| at.get(parent.as_str()).copied())
        else {
            break;
        };
        if next <= index {
            break;
        }
        index = next;
    }
    deepest.map(|index| entries[index].comparison_id())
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
                subject: oid,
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
            })
        );
    }

    #[test]
    fn a_merges_second_side_is_not_on_its_line_of_first_parents() {
        // m merges a (its first parent) and s; s is listed between them.
        let span = [("m", parents(&["a", "s"])), ("s", parents(&["root"]))];
        let problem = first_parent_range(&rows(&span)).expect_err("not one line");
        assert_eq!(problem.title, "These 2 rows are not one line of history");
        assert_eq!(
            problem.reason,
            "\u{201c}s\u{201d} (s) came in through the merge m, not along its line. Select \
             the merge\u{2019}s line to review what it brought in, or only rows on one side of \
             it."
        );
        assert_eq!(problem.line, parents(&["m"]));
        assert!(problem.through_merge);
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
    fn a_row_of_another_branch_at_the_oldest_end_is_not_in_the_newests_history() {
        let span = [("b", parents(&["a"])), ("x", parents(&["root"]))];
        let problem = first_parent_range(&rows(&span)).expect_err("not one line");
        assert!(!problem.through_merge);
        assert_eq!(problem.line, parents(&["b"]));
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
        let problem = first_parent_range(&rows(&span)).expect_err("no parent");
        assert_eq!(problem.title, "The first commit has nothing before it");
        assert_eq!(problem.line, parents(&["b", "a"]));
    }
}
