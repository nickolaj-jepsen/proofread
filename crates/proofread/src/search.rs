//! A search of the open repository's history, as the history column shows it:
//! what was typed, what of it cannot be asked, and the commits found so far.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter, Escape, Input, InputState, MoveDown};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, Size, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, size,
};
use proofread_git::{HistoryMatch, HistorySearchPage};
use proofread_review::ComparisonId;
use proofread_search::Query;

use crate::Proofread;
use crate::identity;
use proofread_ui_repositories::history::{self, SelectHandler, Sought};

pub(crate) const PLACEHOLDER: &str = "Search commits";

/// How long the field is left alone before what is in it is searched for: a
/// search for content reads commits on every core.
pub(crate) const PAUSE: std::time::Duration = std::time::Duration::from_millis(180);

/// What the field takes, as the Syntax button lists it.
const SYNTAX: [(&str, &str); 9] = [
    (
        "word",
        "in the subject or the description; the start of a commit id",
    ),
    ("\"two words\"", "exactly that"),
    ("/pattern/", "a regular expression"),
    (
        "content: added: removed:",
        "in a line the commit adds or removes",
    ),
    ("path:src/**", "commits that touch such files"),
    ("author:ada", "part of the author's name"),
    ("on:main", "commits a branch or tag holds"),
    ("after:2w before:2026-12-10", "by the day it was written"),
    ("is:merge", "merge commits"),
];

const SYNTAX_RULES: &str = "Lower case finds any case; a capital only its own. \
     A - before anything leaves those commits out.";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Progress {
    Reading,
    Done,
    Stopped,
    Failed(String),
}

/// The commits a search has found, and how far down the history it has looked.
#[derive(Default)]
struct Found {
    matches: Vec<HistoryMatch>,
    by_commit: HashMap<ComparisonId, usize>,
    searched: usize,
}

impl Found {
    fn add(&mut self, page: &HistorySearchPage) {
        for found in page.matches() {
            self.by_commit
                .insert(found.entry().comparison_id(), self.matches.len());
            self.matches.push(found.clone());
        }
        self.searched = self.searched.max(page.searched());
    }
}

pub(crate) struct SearchScope {
    query: String,
    /// What of the query is not asked of any commit, and why.
    unused: Vec<String>,
    is_asked: bool,
    found: Found,
    /// What the search before this one found, shown until this one has its
    /// first part: the list does not empty and fill at every letter typed.
    earlier: Option<Found>,
    /// The branches and tags its `on:` terms name, as they were typed.
    only_on: Vec<String>,
    total: usize,
    next: Option<String>,
    unknown_refs: Vec<String>,
    unread: usize,
    progress: Progress,
    notice: Option<String>,
}

impl SearchScope {
    pub(crate) fn new(query: String) -> Self {
        let read = Query::parse(&query);
        let mut unused: Vec<String> = read
            .terms()
            .iter()
            .filter_map(|term| Some(format!("`{}` {}.", &query[term.span()], term.problem()?)))
            .collect();
        if read.has_reviewed() {
            unused.push(
                "`is:reviewed` and `is:unreviewed` find nothing yet: a search is not told \
                 which commits you reviewed."
                    .to_owned(),
            );
        }
        let is_asked = !read.is_empty();
        Self {
            query,
            unused,
            is_asked,
            found: Found::default(),
            earlier: None,
            only_on: only_on(&read).map(|term| term.value().to_owned()).collect(),
            total: 0,
            next: None,
            unknown_refs: Vec::new(),
            unread: 0,
            progress: match is_asked {
                true => Progress::Reading,
                false => Progress::Done,
            },
            notice: None,
        }
    }

    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    /// Whether anything of the query can be asked of a commit.
    pub(crate) fn is_asked(&self) -> bool {
        self.is_asked
    }

    /// Whether an `on:` of the search names this branch or tag, by its short
    /// name or its whole one.
    pub(crate) fn is_only_on(&self, short: &str, whole: &str) -> bool {
        self.only_on
            .iter()
            .any(|name| name == short || name == whole)
    }

    /// Keeps on show what `earlier` found, for as long as this search has no
    /// part of its own.
    pub(crate) fn showing(mut self, earlier: Option<SearchScope>) -> Self {
        self.earlier = earlier
            .filter(|_| self.is_reading())
            .map(|earlier| earlier.earlier.unwrap_or(earlier.found));
        self
    }

    fn shown(&self) -> &Found {
        self.earlier.as_ref().unwrap_or(&self.found)
    }

    pub(crate) fn matches(&self) -> &[HistoryMatch] {
        &self.shown().matches
    }

    pub(crate) fn holds(&self, commit: &ComparisonId) -> bool {
        self.shown().by_commit.contains_key(commit)
    }

    /// How the commit at `index` of the history stands: found, passed by, or
    /// not come to yet. The search asks the commits in the history's order.
    pub(crate) fn sought(&self, commit: &ComparisonId, index: usize) -> Sought<'_> {
        let shown = self.shown();
        match shown.by_commit.get(commit).map(|at| &shown.matches[*at]) {
            _ if !self.is_asked => Sought::Unasked,
            Some(found) => Sought::Found {
                subject: found.subject(),
                lines: found.lines(),
            },
            None if index < shown.searched => Sought::Passed,
            None => Sought::Unasked,
        }
    }

    /// How a row above every commit stands: one that is no commit, so a search
    /// that has begun has passed it by.
    pub(crate) fn sought_above(&self) -> Sought<'_> {
        match self.is_asked && self.shown().searched > 0 {
            true => Sought::Passed,
            false => Sought::Unasked,
        }
    }

    /// Adds one part of the search and says where the next begins. A part that
    /// asked no further commit ends the search, whatever it says about more.
    pub(crate) fn take(&mut self, page: HistorySearchPage) -> Option<String> {
        let went_on = page.searched() > self.found.searched;
        self.earlier = None;
        self.found.add(&page);
        self.total = page.total();
        self.unread += page.unread();
        self.unknown_refs = page.unknown_refs().to_vec();
        self.next = page.next().filter(|_| went_on).map(str::to_owned);
        if self.next.is_none() {
            self.progress = Progress::Done;
        }
        self.next.clone()
    }

    pub(crate) fn fail(&mut self, problem: String) {
        self.earlier = None;
        self.progress = Progress::Failed(problem);
    }

    pub(crate) fn stop(&mut self) {
        if self.progress == Progress::Reading {
            self.earlier = None;
            self.progress = Progress::Stopped;
        }
    }

    /// Where a stopped search goes on, once it is reading again.
    pub(crate) fn go_on(&mut self) -> Option<String> {
        if self.progress != Progress::Stopped {
            return None;
        }
        self.progress = Progress::Reading;
        self.next.clone()
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.progress == Progress::Reading
    }

    pub(crate) fn note(&mut self, notice: Option<String>) {
        self.notice = notice;
    }

    /// `only` is whether the commits found are listed on their own.
    fn summary(&self, only: bool) -> String {
        let found = self.found.matches.len();
        let commits = |count: usize| format!("{count} commit{}", if count == 1 { "" } else { "s" });
        match &self.progress {
            _ if !self.is_asked => {
                "Nothing was searched: the search needs a correction.".to_owned()
            }
            Progress::Reading if self.total == 0 => "Searching…".to_owned(),
            Progress::Reading => format!(
                "Searching… {found} found in {} of {}",
                self.found.searched,
                commits(self.total)
            ),
            Progress::Stopped => format!(
                "Stopped: {found} found in {} of {}",
                self.found.searched,
                commits(self.total)
            ),
            Progress::Failed(_) => "The search could not finish.".to_owned(),
            Progress::Done if found == 0 => format!("No match in {}", commits(self.total)),
            Progress::Done if found == 1 => "1 commit matches".to_owned(),
            Progress::Done if only => format!("{found} commits match · newest first"),
            Progress::Done => format!("{found} commits match"),
        }
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = self.unused.clone();
        notes.extend(
            self.unknown_refs.iter().map(|name| {
                format!("`on:{name}` is not asked: no branch or tag here has that name.")
            }),
        );
        if self.unread > 0 {
            notes.push(format!(
                "{} could not be read and {} left out.",
                match self.unread {
                    1 => "1 commit's change".to_owned(),
                    more => format!("The changes of {more} commits"),
                },
                if self.unread == 1 { "is" } else { "are" }
            ));
        }
        notes
    }
}

/// The `on:` terms of a query that narrow it, not those that leave commits out.
fn only_on(query: &Query) -> impl Iterator<Item = &proofread_search::Term> {
    query
        .terms()
        .iter()
        .filter(|term| term.label() == "on" && !term.is_negated() && term.problem().is_none())
}

/// What is typed, with its `on:` terms for this branch or tag taken out; or,
/// when it has none, with one for the short name added.
pub(crate) fn toggled_on(typed: &str, short: &str, whole: &str) -> String {
    let read = Query::parse(typed);
    let named: Vec<_> = only_on(&read)
        .filter(|term| term.value() == short || term.value() == whole)
        .map(proofread_search::Term::span)
        .collect();
    if named.is_empty() {
        let typed = typed.trim_end();
        return match typed.is_empty() {
            true => format!("on:{short}"),
            false => format!("{typed} on:{short}"),
        };
    }
    let mut kept = String::with_capacity(typed.len());
    let mut from = 0;
    for span in named {
        kept.push_str(&typed[from..span.start]);
        // The space after the term goes with it.
        from = span.end + typed[span.end..].len() - typed[span.end..].trim_start().len();
    }
    kept.push_str(&typed[from..]);
    kept.trim_end().to_owned()
}

/// The field, and below it what a search has to say for itself.
pub(crate) fn band(
    input: &Entity<InputState>,
    scope: Option<&SearchScope>,
    only: bool,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
    let escaped = input.clone();
    let (view, below) = (cx.entity(), cx.entity());
    let field = div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        // Esc empties the field before it leaves it.
        .on_action(move |_: &Escape, window, cx| {
            if !escaped.read(cx).value().is_empty() {
                escaped.update(cx, |field, cx| field.clean(window, cx));
            }
            view.update(cx, |this, cx| this.focus_history_list(window, cx));
        })
        // The field passes Enter on once it has said so. Nothing above takes
        // it, and the key would then reach the field a second time.
        .on_action(|_: &Enter, _, _| {})
        // Down leaves the field for the list and keeps the search.
        .capture_action(move |_: &MoveDown, window, cx| {
            below.update(cx, |this, cx| this.focus_history_list(window, cx));
            // The key leaves the field; it does not also move the selection.
            cx.stop_propagation();
        })
        .child(
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .id("proofread-history-search")
                    .small()
                    .prefix(IconName::Search)
                    .cleanable(true)
                    .aria_label(PLACEHOLDER),
            ),
        )
        .child(syntax_help(cx));
    let status = scope.map(|scope| {
        let summary = scope.summary(only);
        let problem = match &scope.progress {
            Progress::Failed(problem) => Some(problem.clone()),
            _ => None,
        };
        let notes = scope.notes();
        let notice = scope.notice.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id("proofread-search-summary")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(summary.clone())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(proofread_theme::SMALL)
                            .text_color(muted)
                            .child(summary),
                    )
                    .when(scope.progress == Progress::Reading, |this| {
                        this.child(
                            Button::new("proofread-search-stop")
                                .xsmall()
                                .outline()
                                .flex_shrink_0()
                                .label("Stop")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.stop_history_search(cx);
                                })),
                        )
                    })
                    .when(scope.progress == Progress::Stopped, |this| {
                        this.child(
                            Button::new("proofread-search-go-on")
                                .xsmall()
                                .outline()
                                .flex_shrink_0()
                                .label("Search the rest")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.go_on_with_history_search(cx);
                                })),
                        )
                    })
                    .when(scope.is_asked, |this| {
                        this.child(
                            Button::new("proofread-search-only")
                                .xsmall()
                                .ghost()
                                .flex_shrink_0()
                                .selected(only)
                                .label("Only matches")
                                .tooltip(match only {
                                    true => "Show the graph again, with the other commits faint",
                                    false => "List the commits found on their own",
                                })
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.toggle_search_only(cx);
                                })),
                        )
                    })
                    .when(problem.is_some(), |this| {
                        this.child(
                            Button::new("proofread-search-again")
                                .xsmall()
                                .outline()
                                .flex_shrink_0()
                                .label("Search again")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.search_history_again(cx);
                                })),
                        )
                    }),
            )
            .children(problem.into_iter().chain(notice).map(|words| {
                div()
                    .id("proofread-search-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(words.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(proofread_theme::SMALL)
                    .text_color(danger)
                    .child(words)
            }))
            .children(notes.into_iter().enumerate().map(|(index, words)| {
                div()
                    .id(("proofread-search-note", index))
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(proofread_theme::SMALL)
                    .text_color(muted)
                    .child(words)
            }))
    });
    div()
        .id("proofread-search-band")
        .key_context(crate::HISTORY_SEARCH_KEY_CONTEXT)
        .role(Role::Search)
        .test_support()
        .aria_label(PLACEHOLDER)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .px(proofread_theme::INSET)
        .py_2()
        .border_b_1()
        .border_color(border)
        .child(field)
        .children(status)
        .into_any_element()
}

fn syntax_help(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, foreground, mono) = (
        theme.muted_foreground,
        theme.foreground,
        theme.mono_font_family.clone(),
    );
    Popover::new("proofread-search-syntax-popover")
        .anchor(gpui_kit::Anchor::TopRight)
        .trigger(
            Button::new("proofread-search-syntax")
                .small()
                .ghost()
                .label("Syntax")
                .accessibility_label("Search syntax")
                .tooltip("What the search field takes"),
        )
        .content(move |_, _, _| {
            div()
                .id("proofread-search-syntax-list")
                .flex()
                .flex_col()
                .gap_1()
                .max_w(proofread_theme::at_base(420.))
                .text_size(proofread_theme::SMALL)
                .children(SYNTAX.iter().map(|(form, meaning)| {
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(proofread_theme::at_base(176.))
                                .font_family(mono.clone())
                                .text_color(foreground)
                                .child(*form),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .text_color(muted)
                                .child(*meaning),
                        )
                }))
                .child(
                    div()
                        .pt_1()
                        .whitespace_normal()
                        .text_color(muted)
                        .child(SYNTAX_RULES),
                )
        })
        .into_any_element()
}

/// The commits found, newest first, where the history's graph is otherwise.
pub(crate) fn results(
    scope: &SearchScope,
    scroll: &VirtualListScrollHandle,
    entity: Entity<Proofread>,
    window: &Window,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let row_height = window.rem_size() * history::ROW_HEIGHT_REMS;
    let count = scope.matches().len();
    if count == 0 {
        let words = match scope.is_reading() {
            true => "No commit found yet.",
            false => "No commit to show.",
        };
        return div()
            .id("proofread-search-empty")
            .role(Role::Status)
            .test_support()
            .aria_label(words)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_3()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .child(words)
            .into_any_element();
    }
    let sizes: Rc<Vec<Size<Pixels>>> =
        Rc::new(vec![size(gpui_kit::Pixels::ZERO, row_height); count]);
    let list = v_virtual_list(
        entity,
        "proofread-search-list",
        sizes,
        move |this, range, window, cx| {
            let shown = this.selection().cloned();
            let Some(scope) = this.searched() else {
                return Vec::new();
            };
            let has_keyboard = this.history_has_keyboard(window, cx);
            let now = proofread_clock::Clock::now(cx);
            let on_select: SelectHandler =
                Rc::new(cx.listener(|this, id: &ComparisonId, _, cx| {
                    this.select_search_row(id.clone(), cx)
                }));
            let mut built = Vec::with_capacity(range.len());
            for index in range {
                let Some(found) = scope.matches().get(index) else {
                    continue;
                };
                let selected = shown.as_ref() == Some(&found.entry().comparison_id());
                built.push(row(
                    found,
                    selected,
                    selected && has_keyboard,
                    now,
                    on_select.clone(),
                    window,
                    cx,
                ));
            }
            built
        },
    )
    .track_scroll(scroll);
    div()
        .id("proofread-search-results")
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(list)
        .into_any_element()
}

fn row(
    found: &HistoryMatch,
    selected: bool,
    has_keyboard: bool,
    now: i64,
    on_select: SelectHandler,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let entry = found.entry();
    let row_height = window.rem_size() * history::ROW_HEIGHT_REMS;
    let age = proofread_clock::relative(now, entry.authored_seconds());
    let mut meta = format!("{} · {} · {age}", entry.short_oid(), entry.author());
    match found.lines() {
        0 => {}
        1 => meta.push_str(" · 1 line"),
        lines => meta.push_str(&format!(" · {lines} lines")),
    }
    let id = entry.comparison_id();
    div()
        .id(identity::search_row(entry.oid()))
        .role(Role::ListItem)
        .test_support()
        .aria_label(format!("{} · {meta}", entry.subject()))
        .aria_selected(selected)
        .relative()
        .flex_shrink_0()
        .w_full()
        .h(row_height)
        .flex()
        .flex_col()
        .justify_center()
        .gap_1()
        .px(proofread_theme::INSET)
        .text_color(theme.foreground)
        .when(selected, |this| this.bg(theme.list_active))
        .when(!selected, |this| {
            this.hover(|style| style.bg(theme.list_hover))
        })
        .when(has_keyboard, |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(theme.ring),
            )
        })
        .child(
            div()
                .id(identity::search_subject(entry.oid()))
                .test_support()
                .aria_label(entry.subject().to_owned())
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::BODY)
                .when(selected, |this| this.font_semibold())
                .child(history::marked(
                    entry.subject(),
                    found.subject(),
                    theme.primary,
                )),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(meta),
        )
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx)
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::SearchScope;

    #[test]
    fn a_term_that_cannot_be_asked_is_named_with_its_reason() {
        let scope = SearchScope::new("reader after:soon is:open".to_owned());
        assert!(scope.is_asked());
        assert_eq!(
            scope.notes(),
            [
                "`after:soon` takes a day, as in 2026-12-10, or an age, as in 3d or 2w.",
                "`is:open` takes merge, reviewed, unreviewed.",
            ]
        );
        assert_eq!(scope.summary(false), "Searching…");
    }

    #[test]
    fn a_search_of_nothing_usable_is_not_asked() {
        let scope = SearchScope::new("after:soon".to_owned());
        assert!(!scope.is_asked());
        assert!(!scope.is_reading());
        assert_eq!(
            scope.summary(false),
            "Nothing was searched: the search needs a correction."
        );
    }

    #[test]
    fn a_branch_is_added_to_a_search_and_taken_out_again() {
        let on = |typed: &str| super::toggled_on(typed, "main", "refs/heads/main");
        assert_eq!(on(""), "on:main");
        assert_eq!(on("reader  "), "reader on:main");
        assert_eq!(on("on:main"), "");
        assert_eq!(on("reader on:main author:ada"), "reader author:ada");
        assert_eq!(on("on:refs/heads/main \"two  words\""), "\"two  words\"");
        assert_eq!(on("on:topic"), "on:topic on:main", "one of several");
        assert_eq!(
            on("-on:main"),
            "-on:main on:main",
            "a term that leaves the branch out is not the button's"
        );
        let scope = SearchScope::new("fix on:main -on:topic".to_owned());
        assert!(scope.is_only_on("main", "refs/heads/main"));
        assert!(!scope.is_only_on("topic", "refs/heads/topic"));
    }

    #[test]
    fn reviewed_is_said_to_find_nothing_yet() {
        let scope = SearchScope::new("is:reviewed".to_owned());
        assert_eq!(scope.notes().len(), 1);
        assert!(
            scope.notes()[0].contains("find nothing yet"),
            "{:?}",
            scope.notes()
        );
    }
}
