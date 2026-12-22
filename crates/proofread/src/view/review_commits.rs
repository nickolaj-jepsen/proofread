//! The commits of a branch review: their list, and narrowing the review to
//! some of them.

use std::collections::HashSet;

use gpui_kit::component::menu::PopupMenuItem;
use proofread_comparison::BranchComparison;
use proofread_git::HistoryEntry;
use proofread_ui_repositories::graph::{GraphLanes, GraphRow};
use proofread_workspace_store::{SavedCommits, SavedSince};

use super::range::{CommitRange, RangeProblem, RangeRow, first_parent_range};
use super::*;

const COMPOSER_OPEN: &str = "Close the finding you are writing before showing other commits. \
                             Esc keeps what you typed: nothing is lost.";

/// The commits a review adds, newest first, as the history draws them.
pub(crate) struct ListedCommits {
    entries: Vec<HistoryEntry>,
    rows: HashMap<String, usize>,
    graph: Vec<GraphRow>,
    gutter_lanes: usize,
    truncated: bool,
}

impl ListedCommits {
    pub(crate) fn of(review: &BranchComparison) -> Self {
        let entries: Vec<HistoryEntry> = review.commits().iter().map(HistoryEntry::from).collect();
        let mut lanes = GraphLanes::new();
        let graph: Vec<GraphRow> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let tip = [review.head().name()];
                let refs = if index == 0 { &tip[..] } else { &[] };
                lanes.push_refs(entry.oid(), entry.parents(), refs)
            })
            .collect();
        Self {
            gutter_lanes: graph.iter().map(GraphRow::lanes).max().unwrap_or(1),
            truncated: review.commits_truncated(),
            rows: entries
                .iter()
                .enumerate()
                .map(|(row, entry)| (entry.oid().to_owned(), row))
                .collect(),
            entries,
            graph,
        }
    }

    fn position(&self, oid: &str) -> Option<usize> {
        self.rows.get(oid).copied()
    }

    /// The rows the review is narrowed to, the newest first.
    fn rows_of(&self, commits: &SavedCommits) -> Option<(usize, usize)> {
        Some((
            self.position(&commits.newest)?,
            self.position(&commits.oldest)?,
        ))
    }

    fn range(&self, one: usize, other: usize) -> Result<CommitRange, RangeProblem> {
        let span: Vec<RangeRow> = self
            .entries
            .get(one.min(other)..=one.max(other))
            .unwrap_or_default()
            .iter()
            .map(|entry| RangeRow {
                oid: entry.oid(),
                short: entry.short_oid(),
                subject: entry.subject(),
                parents: entry.parents(),
            })
            .collect();
        first_parent_range(&span)
    }

    /// The commits whose changes a part shows: those `newest` reaches and
    /// `base` does not, with what its merges brought in.
    fn held_by(&self, commits: &SavedCommits) -> Vec<String> {
        let shown = self.reached_from(&commits.newest);
        let before = self.reached_from(&commits.base);
        self.entries
            .iter()
            .zip(shown.iter().zip(before))
            .filter(|(_, (shown, before))| **shown && !before)
            .map(|(entry, _)| entry.oid().to_owned())
            .collect()
    }

    /// Which rows are `oid` or before it. A parent's row is below its child's.
    fn reached_from(&self, oid: &str) -> Vec<bool> {
        let mut reached = vec![false; self.entries.len()];
        if let Some(at) = self.position(oid) {
            reached[at] = true;
        }
        for at in 0..reached.len() {
            if reached[at] {
                for parent in self.entries[at].parents() {
                    if let Some(parent) = self.position(parent) {
                        reached[parent] = true;
                    }
                }
            }
        }
        reached
    }

    /// The commits on the line of first parents from `newest` down to `base`.
    fn between(&self, base: &str, newest: &str) -> Option<SavedCommits> {
        let mut at = self.position(newest)?;
        loop {
            let entry = &self.entries[at];
            let parent = entry.parents().first()?;
            if parent == base {
                return Some(SavedCommits {
                    base: base.to_owned(),
                    oldest: entry.oid().to_owned(),
                    newest: newest.to_owned(),
                });
            }
            at = self.position(parent).filter(|next| *next > at)?;
        }
    }
}

fn counted(count: usize, truncated: bool) -> String {
    match (count, truncated) {
        (1, false) => "1 commit".to_owned(),
        (count, false) => format!("{count} commits"),
        (count, true) => format!("The newest {count} commits"),
    }
}

impl Proofread {
    /// Whether the list column holds the commits of the branch review that is
    /// open, which the history's keys then move through.
    pub(super) fn lists_review_commits(&self, cx: &App) -> bool {
        self.review.column.tab == ColumnTab::Commits
            && self.review.branch.is_some()
            && !self.reviewing_uncommitted()
            && self.files_navigator(cx)
    }

    /// Shows all of the review (neither is given), what is new in it, or some
    /// of its commits.
    pub(crate) fn show_part(
        &mut self,
        new_only: bool,
        commits: Option<SavedCommits>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(branch) = self.review.branch.as_ref() else {
            return false;
        };
        let since = branch.since().cloned().map(|since| SavedSince {
            shown: new_only,
            ..since
        });
        if new_only && since.is_none() {
            return false;
        }
        self.review.column.commits_note = None;
        if since.as_ref() == branch.since() && commits.as_ref() == branch.commits() {
            cx.notify();
            return true;
        }
        // A finding being written is on a line of what is shown.
        if (commits.is_some() || branch.commits().is_some()) && self.composer_open() {
            self.review.column.commits_note = Some(COMPOSER_OPEN.to_owned());
            cx.notify();
            return false;
        }
        let request = branch.request().clone();
        self.show_branch_part(request, since, commits, cx);
        true
    }

    fn show_all_commits(&mut self, cx: &mut Context<Self>) {
        if self.show_part(false, None, cx) {
            self.review.column.commit_anchor = None;
        }
    }

    fn show_commits_at(&mut self, one: usize, other: usize, cx: &mut Context<Self>) -> bool {
        let Some(listed) = self.listed_commits() else {
            return false;
        };
        match listed.range(one, other) {
            Ok(range) => self.show_part(
                false,
                Some(SavedCommits {
                    base: range.base,
                    oldest: range.oldest,
                    newest: range.newest,
                }),
                cx,
            ),
            Err(problem) => {
                self.review.column.commits_note = Some(if one == other {
                    "This is the repository\u{2019}s first commit, so there is nothing before it \
                     to compare it with. Open it in the history to see what it adds."
                        .to_owned()
                } else {
                    format!("{}. {}", problem.title, problem.reason)
                });
                cx.notify();
                false
            }
        }
    }

    fn show_one_commit(&mut self, at: usize, cx: &mut Context<Self>) {
        let oid = self
            .listed_commits()
            .and_then(|listed| Some(listed.entries.get(at)?.oid().to_owned()));
        if self.show_commits_at(at, at, cx) {
            self.review.column.commit_anchor = oid;
        }
    }

    fn listed_commits(&self) -> Option<Rc<ListedCommits>> {
        self.review.branch.as_ref()?.listed().cloned()
    }

    fn shown_rows(&self) -> Option<(usize, usize)> {
        let branch = self.review.branch.as_ref()?;
        branch.listed()?.rows_of(branch.commits()?)
    }

    fn extend_commits_to(&mut self, end: usize, cx: &mut Context<Self>) {
        let Some(listed) = self.listed_commits() else {
            return;
        };
        let anchor = self
            .shown_rows()
            .map(|(newest, _)| newest)
            .map(|newest| self.anchor_row(&listed).unwrap_or(newest));
        match anchor {
            Some(anchor) => {
                self.show_commits_at(anchor, end, cx);
            }
            None => self.show_one_commit(end, cx),
        }
    }

    fn anchor_row(&self, listed: &ListedCommits) -> Option<usize> {
        listed.position(self.review.column.commit_anchor.as_deref()?)
    }

    /// Moves to the commit below or above the ones shown. All of the changes
    /// is the row above the newest commit.
    pub(super) fn step_review_commit(&mut self, older: bool, cx: &mut Context<Self>) {
        let count = self
            .listed_commits()
            .map_or(0, |listed| listed.entries.len());
        let next = match (self.shown_rows(), older) {
            (None, true) => Some(0),
            (None, false) => return,
            (Some((_, oldest)), true) => Some(oldest + 1),
            (Some((newest, _)), false) => newest.checked_sub(1),
        };
        match next {
            Some(next) if next >= count => return,
            Some(next) => self.show_one_commit(next, cx),
            None => self.show_all_commits(cx),
        }
        self.reveal_commit_row();
    }

    pub(super) fn show_edge_commit(&mut self, last: bool, cx: &mut Context<Self>) {
        match self.listed_commits() {
            Some(listed) if last && !listed.entries.is_empty() => {
                self.show_one_commit(listed.entries.len() - 1, cx);
            }
            _ => self.show_all_commits(cx),
        }
        self.reveal_commit_row();
    }

    /// Grows or shrinks the commits shown by one step along their line: rows a
    /// merge brought in beside it are passed over.
    pub(super) fn extend_review_commits(&mut self, older: bool, cx: &mut Context<Self>) {
        let (Some(listed), Some((newest, oldest))) = (self.listed_commits(), self.shown_rows())
        else {
            self.step_review_commit(older, cx);
            return;
        };
        let anchor = self.anchor_row(&listed).unwrap_or(newest);
        let end = if anchor == newest { oldest } else { newest };
        let mut rows: Box<dyn Iterator<Item = usize>> = if older {
            Box::new(end + 1..listed.entries.len())
        } else {
            Box::new((0..end).rev())
        };
        if let Some(end) = rows.find(|end| listed.range(anchor, *end).is_ok()) {
            self.show_commits_at(anchor, end, cx);
            self.reveal_commit_row();
        }
    }

    /// Returns whether the review was narrowed to some of its commits.
    pub(super) fn leave_commits(&mut self, cx: &mut Context<Self>) -> bool {
        let narrowed = self
            .review
            .branch
            .as_ref()
            .is_some_and(|branch| branch.commits().is_some());
        if narrowed {
            self.show_all_commits(cx);
        }
        narrowed
    }

    /// Narrows the review to the commits `finding` was written on, if its
    /// line is only there.
    pub(super) fn show_commits_of_finding(
        &mut self,
        finding: &proofread_review::Finding,
        cx: &mut Context<Self>,
    ) -> bool {
        let written = finding.written_against();
        let commits = self
            .listed_commits()
            .and_then(|listed| listed.between(written.base_revision(), written.head_revision()));
        let shown = self
            .review
            .branch
            .as_ref()
            .and_then(|branch| branch.commits());
        let Some(commits) =
            commits.filter(|commits| finding.is_unmatched() && Some(commits) != shown)
        else {
            return false;
        };
        self.show_part(false, Some(commits), cx)
    }

    fn reveal_commit_row(&self) {
        let row = self.shown_rows().map_or(0, |(newest, oldest)| {
            let anchored = self
                .listed_commits()
                .and_then(|listed| self.anchor_row(&listed));
            1 + if anchored == Some(newest) {
                oldest
            } else {
                newest
            }
        });
        self.review
            .column
            .commits_scroll
            .scroll_to_item(row, gpui_kit::ScrollStrategy::Nearest);
    }

    pub(super) fn review_commit_list(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let listed = self.listed_commits()?;
        let theme = cx.theme();
        let note = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .role(Role::Status)
                .test_support()
                .aria_label(text)
                .flex_shrink_0()
                .px(proofread_theme::INSET)
                .py_1()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        if listed.entries.is_empty() {
            return Some(
                note(
                    "proofread-branch-commits-empty",
                    "The feature has no commits of its own.",
                )
                .into_any_element(),
            );
        }
        let truncated = listed.truncated.then(|| {
            note(
                "proofread-branch-commits-truncated",
                "Older commits are not listed.",
            )
        });
        let row_height = window.rem_size() * history::ROW_HEIGHT_REMS;
        let sizes = Rc::new(vec![
            size(gpui_kit::Pixels::ZERO, row_height);
            listed.entries.len() + 1
        ]);
        let scroll = self.review.column.commits_scroll.clone();
        let list = v_virtual_list(
            cx.entity(),
            "proofread-branch-commit-rows",
            sizes,
            move |this, rows, window, cx| this.review_commit_rows(&listed, rows, window, cx),
        )
        .track_scroll(&scroll);
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("proofread-branch-commits")
                        .role(Role::List)
                        .test_support()
                        .aria_label("Commits of the feature")
                        .relative()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(list)
                        .vertical_scrollbar(&scroll),
                )
                .children(truncated)
                .into_any_element(),
        )
    }

    fn review_commit_rows(
        &mut self,
        listed: &ListedCommits,
        rows: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let commits = rows.start.saturating_sub(1)..rows.end.saturating_sub(1);
        let uncounted = self.file_counts.missing(
            listed
                .entries
                .get(commits)
                .unwrap_or_default()
                .iter()
                .map(HistoryEntry::oid),
        );
        if !uncounted.is_empty() {
            cx.defer_in(window, move |this, _, cx| this.count_files(uncounted, cx));
        }
        let Some(branch) = self.review.branch.as_ref() else {
            return Vec::new();
        };
        let part: HashSet<String> = match branch.commits() {
            Some(commits) => listed.held_by(commits).into_iter().collect(),
            None if branch.shows_since() => branch
                .ready_comparison()
                .map(|new| new.commits().iter().map(|it| it.id().to_owned()).collect())
                .unwrap_or_default(),
            None => HashSet::new(),
        };
        let one = branch
            .commits()
            .filter(|commits| commits.newest == commits.oldest)
            .map(|commits| commits.newest.clone());
        let everything = !branch.scoped();
        let list_has_keyboard = self.history_focus.contains_focused(window, cx);
        let view = cx.entity();
        let on_select: history::SelectHandler =
            Rc::new(cx.listener(|this, id: &ComparisonId, _, cx| {
                if let Some(at) = this.row_of(id) {
                    this.show_one_commit(at, cx);
                }
            }));
        let on_extend: history::SelectHandler =
            Rc::new(cx.listener(|this, id: &ComparisonId, _, cx| {
                if let Some(at) = this.row_of(id) {
                    this.extend_commits_to(at, cx);
                }
            }));
        let column = self
            .split
            .read(cx)
            .sizes()
            .get(usize::from(self.sidebar_shown()))
            .copied()
            .unwrap_or(rems(self.history_width_rem).to_pixels(window.rem_size()));
        let quiet = self.open_menu.is_some();
        let menu_target = self
            .open_menu
            .as_ref()
            .and_then(|open| open.target.as_deref());
        let now = proofread_clock::Clock::now(cx);
        rows.filter_map(|row| {
            let Some(at) = row.checked_sub(1) else {
                return Some(history::every_commit_row(
                    "All changes",
                    &counted(listed.entries.len(), listed.truncated),
                    listed.gutter_lanes,
                    everything,
                    list_has_keyboard,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.show_all_commits(cx)),
                    window,
                    cx,
                ));
            };
            let entry = listed.entries.get(at)?;
            Some(history::commit_row(
                entry,
                listed.graph.get(at)?,
                listed.gutter_lanes,
                None,
                history::RowSelection {
                    selected: one.as_deref() == Some(entry.oid()),
                    in_range: part.contains(entry.oid()),
                    menu_target: menu_target == Some(entry.oid()),
                    previewed: false,
                    list_has_keyboard,
                    pulse: false,
                    on_select: on_select.clone(),
                    on_extend: on_extend.clone(),
                },
                now,
                &row_menus(&view, entry.oid()),
                history::RowHints {
                    quiet,
                    column,
                    files: self.file_counts.of(entry.oid()),
                    sought: history::Sought::Unasked,
                },
                window,
                cx,
            ))
        })
        .collect()
    }

    fn row_of(&self, id: &ComparisonId) -> Option<usize> {
        let listed = self.listed_commits()?;
        listed
            .entries
            .iter()
            .position(|entry| &entry.comparison_id() == id)
    }

    /// What part of the review is shown, and the way to the rest of it. Nothing
    /// for a whole review with nothing new in it.
    pub(super) fn render_part_band(
        &self,
        branch: &BranchReview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = self.review.column.commits_note.clone();
        if branch.since().is_none() && branch.commits().is_none() && note.is_none() {
            return div().into_any_element();
        }
        let theme = cx.theme();
        let (muted, border, danger) = (theme.muted_foreground, theme.border, theme.danger);
        let steps = branch
            .commits()
            .and_then(|commits| self.commit_steps(branch.listed()?, commits, cx));
        div()
            .id("proofread-branch-scope")
            .test_support()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px(proofread_theme::INSET)
            .py_1()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(div().flex_shrink_0().child(branch::scope_choices(
                        branch,
                        steps.as_ref().map(|steps| steps.label.clone()),
                        cx,
                    )))
                    .when_some(steps, |this, steps| {
                        this.child(steps.buttons).child(
                            div()
                                .id("proofread-review-scope-subject")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(steps.subject.clone())
                                .min_w_0()
                                .truncate()
                                .text_size(proofread_theme::SMALL)
                                .text_color(muted)
                                .child(steps.subject),
                        )
                    }),
            )
            .when_some(note, |this, note| {
                this.child(
                    div()
                        .id("proofread-review-scope-note")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(note.clone())
                        .whitespace_normal()
                        .text_size(proofread_theme::SMALL)
                        .text_color(danger)
                        .child(note),
                )
            })
            .into_any_element()
    }

    fn commit_steps(
        &self,
        listed: &ListedCommits,
        commits: &SavedCommits,
        cx: &mut Context<Self>,
    ) -> Option<CommitSteps> {
        let (newest, oldest) = listed.rows_of(commits)?;
        let total = listed.entries.len();
        let (label, subject) = if newest == oldest {
            let label = if listed.truncated {
                "1 commit".to_owned()
            } else {
                format!("Commit {} of {total}", total - newest)
            };
            (label, listed.entries[newest].subject().to_owned())
        } else {
            (
                counted(listed.held_by(commits).len(), false),
                format!(
                    "{} to {}",
                    listed.entries[oldest].short_oid(),
                    listed.entries[newest].short_oid()
                ),
            )
        };
        let step = |id: &'static str, icon, words: &'static str, older: bool, off: bool| {
            Button::new(id)
                .small()
                .ghost()
                .icon(icon)
                .accessibility_label(words)
                .tooltip(words)
                .disabled(off)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.step_review_commit(older, cx);
                }))
        };
        let buttons = div()
            .flex()
            .flex_shrink_0()
            .child(step(
                "proofread-review-scope/older",
                IconName::ChevronLeft,
                "Older commit",
                true,
                oldest + 1 >= total,
            ))
            .child(step(
                "proofread-review-scope/newer",
                IconName::ChevronRight,
                "Newer commit",
                false,
                newest == 0,
            ))
            .into_any_element();
        Some(CommitSteps {
            label,
            subject,
            buttons,
        })
    }
}

struct CommitSteps {
    label: String,
    subject: String,
    buttons: AnyElement,
}

fn row_menus(view: &Entity<Proofread>, oid: &str) -> history::RowMenus {
    let (view, oid) = (view.clone(), oid.to_owned());
    history::RowMenus {
        row: Rc::new(move |menu, window, cx| {
            review_menu::track_open(&view, window, cx, Some(oid.clone()));
            let item =
                |label: &'static str, act: fn(&mut Proofread, &str, &mut Context<Proofread>)| {
                    let (view, oid) = (view.clone(), oid.clone());
                    PopupMenuItem::new(label)
                        .on_click(move |_, _, cx| view.update(cx, |this, cx| act(this, &oid, cx)))
                };
            menu.item(item("Show only this commit", |this, oid, cx| {
                if let Some(at) = this.listed_commits().and_then(|it| it.position(oid)) {
                    this.show_one_commit(at, cx);
                }
            }))
            .item(item("Open in the history", |this, oid, cx| {
                this.open_branch_commit(oid, cx);
            }))
            .separator()
            .item(item("Copy commit id", |_, oid, cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(oid.to_owned()));
            }))
        }),
        reveal: Rc::new(|_, _| {}),
        hover: Rc::new(|_| {}),
        keyboard: None,
    }
}

#[cfg(test)]
mod tests {
    use proofread_comparison::{BranchCommit, Comparison, Snapshot, SnapshotId};

    use super::*;

    /// Newest first: `m` merged `s` into the line `c`, `b`, `a`.
    fn listed() -> ListedCommits {
        let commit = |id: &str, parents: &[&str]| {
            BranchCommit::new(id, id, "Ada", 1)
                .with_parents(parents.iter().map(|it| (*it).to_owned()).collect())
        };
        let snapshot = |id| Snapshot::new(SnapshotId::new(id), id);
        let review = BranchComparison::new(
            PinnedRevision::new("main", "root"),
            PinnedRevision::new("topic", "m"),
            Some("root".to_owned()),
            BranchComparisonMode::MergeBase,
            Comparison::new(
                ComparisonId::new("c"),
                snapshot("o"),
                snapshot("m"),
                Vec::new(),
            ),
        )
        .unwrap()
        .with_commits(
            vec![
                commit("m", &["c", "s"]),
                commit("s", &["a"]),
                commit("c", &["b"]),
                commit("b", &["a"]),
                commit("a", &["root"]),
            ],
            false,
        );
        ListedCommits::of(&review)
    }

    #[test]
    fn a_part_holds_what_its_merges_brought_in() {
        let listed = listed();
        let range = listed.range(0, 2).expect("one line");
        assert_eq!((range.base.as_str(), range.commits.len()), ("b", 3));
        let commits = SavedCommits {
            base: range.base,
            oldest: range.oldest,
            newest: range.newest,
        };
        assert_eq!(listed.held_by(&commits), ["m", "s", "c"]);
        let merge = SavedCommits {
            base: "c".to_owned(),
            oldest: "m".to_owned(),
            newest: "m".to_owned(),
        };
        assert_eq!(listed.held_by(&merge), ["m", "s"], "also below its row");
        assert!(listed.range(0, 1).is_err(), "s is beside the line");
    }

    #[test]
    fn the_commits_a_finding_was_written_on_are_found_by_their_ends() {
        let listed = listed();
        let between = |base, newest| {
            listed
                .between(base, newest)
                .map(|commits| (commits.oldest, commits.newest))
        };
        let ends = |oldest: &str, newest: &str| Some((oldest.to_owned(), newest.to_owned()));
        assert_eq!(between("b", "c"), ends("c", "c"));
        assert_eq!(between("root", "c"), ends("a", "c"));
        assert_eq!(between("s", "m"), None, "not on the line");
        assert_eq!(between("root", "gone"), None);
    }
}
