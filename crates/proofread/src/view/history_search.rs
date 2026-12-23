use gpui_kit::component::input::{InputEvent, InputState};
use proofread_git::{HistoryScope, HistorySearch, HistorySearchPage};

use super::*;
use crate::search::{self, SearchScope};

/// The history column's search field. It is the window's, not a search's: it
/// is there before anything is typed and keeps what was typed while a file's
/// history or a review is on the column instead.
pub(super) struct SearchField {
    pub(super) input: Entity<InputState>,
    _typed: Subscription,
    _repository: Subscription,
}

/// The commits a search is asked of: a repository, the ref looked at and the
/// refs hidden from its history.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct SearchPlace {
    path: std::path::PathBuf,
    target: Option<String>,
    hidden: proofread_git::HiddenRefs,
}

impl SearchPlace {
    fn shown(local: &crate::local_git::LocalGit) -> Option<Self> {
        Some(Self {
            path: local.summary()?.path().to_path_buf(),
            target: local.target().map(str::to_owned),
            hidden: local.hidden_refs().clone(),
        })
    }
}

impl SearchField {
    pub(super) fn new(
        local: &Entity<crate::local_git::LocalGit>,
        window: &mut Window,
        cx: &mut Context<Proofread>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(search::PLACEHOLDER));
        let typed = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
            InputEvent::Change => this.search_history_for_the_field(true, cx),
            InputEvent::PressEnter { shift, .. } => this.step_history_search(*shift, cx),
            _ => {}
        });
        let repository = cx.subscribe_in(local, window, |this, _, event, window, cx| {
            if matches!(event, crate::local_git::LocalGitEvent::RepositoryChanged) {
                this.keep_the_search_with_what_is_shown(window, cx);
            }
        });
        Self {
            input,
            _typed: typed,
            _repository: repository,
        }
    }
}

impl Proofread {
    pub(crate) fn searched(&self) -> Option<&SearchScope> {
        self.search.as_ref()
    }

    /// The list itself, not a field or a button of its column.
    pub(crate) fn history_has_keyboard(&self, window: &Window, _: &App) -> bool {
        self.history_focus.is_focused(window)
    }

    pub(crate) fn focus_history_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_focus.focus(window, cx);
        cx.notify();
    }

    /// Whether the history column is the open repository's history, where the
    /// field is.
    pub(super) fn history_is_searchable(&self, cx: &App) -> bool {
        self.active == Some(ActiveSource::Local)
            && self.follow.is_none()
            && !self.files_navigator(cx)
            && self.local.read(cx).summary().is_some()
    }

    pub(super) fn focus_history_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.history_is_searchable(cx) {
            return;
        }
        self.show_history(cx);
        self.history_search.input.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
    }

    /// `pause` waits for typing to rest before the search is read.
    fn search_history_for_the_field(&mut self, pause: bool, cx: &mut Context<Self>) {
        let typed = self.history_search.input.read(cx).value();
        let query = typed.trim();
        if self.search.as_ref().map(SearchScope::query) == Some(query) {
            return;
        }
        if query.is_empty() {
            self.leave_history_search();
            cx.notify();
            return;
        }
        self.begin_history_search(query.to_owned(), pause, cx);
    }

    /// Whether the search is narrowed to the commits on this branch or tag.
    pub(super) fn searches_only_on(&self, tip: &proofread_git::RefTip) -> bool {
        self.search
            .as_ref()
            .is_some_and(|scope| scope.is_only_on(&tip.display(), tip.name()))
    }

    /// Puts an `on:` for the branch or tag in the field, or takes it out.
    pub(super) fn toggle_search_on(
        &mut self,
        tip: &proofread_git::RefTip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.history_is_searchable(cx) {
            return;
        }
        let typed = self.history_search.input.read(cx).value();
        let query = search::toggled_on(typed.trim(), &tip.display(), tip.name());
        self.history_search
            .input
            .update(cx, |field, cx| field.set_value(query, window, cx));
        self.search_history_for_the_field(false, cx);
    }

    fn begin_history_search(&mut self, query: String, pause: bool, cx: &mut Context<Self>) {
        // While typing, what the search before found stays on show.
        let earlier = self.search.take().filter(|_| pause);
        self.leave_history_search();
        self.search = Some(SearchScope::new(query).showing(earlier));
        self.search_scroll = VirtualListScrollHandle::new();
        self.read_history_search(None, pause, cx);
        cx.notify();
    }

    /// Drops a search and whatever of it is still being read. What is in the
    /// field stays.
    pub(super) fn leave_history_search(&mut self) {
        self.search = None;
        self.search_request = self.search_request.wrapping_add(1);
        self.search_task = None;
        self.pending_search = None;
        self.search_place = None;
    }

    /// A search belongs to the commits it was asked of. In the same repository
    /// it is asked again when the ref looked at or the hidden refs change;
    /// another repository starts with its history, not with what was sought in
    /// the one before.
    fn keep_the_search_with_what_is_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.advance_pending_search(cx);
        let Some(asked) = self.search_place.clone().filter(|_| self.search.is_some()) else {
            return;
        };
        let shown = SearchPlace::shown(self.local.read(cx));
        if shown.as_ref() == Some(&asked) {
            return;
        }
        if shown.is_some_and(|shown| shown.path == asked.path) {
            self.search_history_again(cx);
            return;
        }
        self.leave_history_search();
        self.history_search
            .input
            .update(cx, |field, cx| field.set_value("", window, cx));
        cx.notify();
    }

    pub(crate) fn search_history_again(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.search.as_ref().map(|scope| scope.query().to_owned()) else {
            return;
        };
        self.begin_history_search(query, false, cx);
    }

    pub(crate) fn stop_history_search(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.search.as_mut() else {
            return;
        };
        scope.stop();
        self.search_request = self.search_request.wrapping_add(1);
        self.search_task = None;
        cx.notify();
    }

    pub(crate) fn go_on_with_history_search(&mut self, cx: &mut Context<Self>) {
        let Some(after) = self.search.as_mut().and_then(SearchScope::go_on) else {
            return;
        };
        self.read_history_search(Some(after), false, cx);
        cx.notify();
    }

    /// Reads the search part after part, from the commit after `after`, for as
    /// long as it stays the window's search. `pause` waits for the typing to
    /// rest first.
    fn read_history_search(&mut self, after: Option<String>, pause: bool, cx: &mut Context<Self>) {
        let Some(scope) = self.search.as_ref().filter(|scope| scope.is_reading()) else {
            return;
        };
        let local = self.local.read(cx);
        let Some(place) = SearchPlace::shown(local) else {
            return;
        };
        let host = local.host().clone();
        let SearchPlace {
            path,
            target,
            hidden,
        } = place.clone();
        let now = proofread_clock::Clock::now(cx);
        let search = HistorySearch::new(scope.query(), now, proofread_clock::local_offset(now));
        self.search_request = self.search_request.wrapping_add(1);
        let request = self.search_request;
        self.search_place = Some(place);
        self.search_task = Some(cx.spawn(async move |this, cx| {
            if pause {
                cx.background_executor().timer(search::PAUSE).await;
            }
            let mut after = after;
            loop {
                let part = {
                    let (host, path, target, hidden, search) = (
                        host.clone(),
                        path.clone(),
                        target.clone(),
                        hidden.clone(),
                        search.clone(),
                    );
                    cx.background_spawn(async move {
                        let scope = match target.as_deref() {
                            Some(name) => HistoryScope::Ref(name),
                            None => HistoryScope::Visible { hidden: &hidden },
                        };
                        host.search_history(&path, scope, &search, after.as_deref())
                            .map_err(|problem| problem.message().to_owned())
                    })
                    .await
                };
                let next = this.update(cx, |this, cx| this.take_search_part(request, part, cx));
                let Ok(Some(next)) = next else {
                    break;
                };
                after = Some(next);
            }
        }));
    }

    fn take_search_part(
        &mut self,
        request: u64,
        part: Result<HistorySearchPage, String>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if request != self.search_request {
            return None;
        }
        let scope = self.search.as_mut()?;
        cx.notify();
        match part {
            Ok(page) => scope.take(page),
            Err(problem) => {
                scope.fail(problem);
                None
            }
        }
    }

    /// Enter in the field goes to the next commit found below the one shown,
    /// Shift+Enter to the one before it, and round at either end. The keyboard
    /// stays in the field, to go on to the one after.
    fn step_history_search(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(scope) = self.search.as_ref() else {
            return;
        };
        let found = scope.matches();
        let Some(last) = found.len().checked_sub(1) else {
            return;
        };
        let at = |commit: &ComparisonId| {
            found
                .iter()
                .position(|found| &found.entry().comparison_id() == commit)
        };
        let step = |index: usize| match back {
            true => index.checked_sub(1).unwrap_or(last),
            false => (index + 1) % found.len(),
        };
        let next = match self.selected.as_ref() {
            None => step(last),
            Some(shown) => match at(shown) {
                Some(index) => step(index),
                // Between two commits found, or above or below them all.
                None => {
                    let entries = self.local.read(cx).history_entries();
                    let row = |commit: &ComparisonId| {
                        entries
                            .iter()
                            .position(|entry| &entry.comparison_id() == commit)
                    };
                    // A commit found that is not read yet is below every row.
                    let below = match row(shown) {
                        Some(shown) => found
                            .iter()
                            .position(|found| {
                                row(&found.entry().comparison_id()).is_none_or(|row| row > shown)
                            })
                            .unwrap_or(found.len()),
                        None => 0,
                    };
                    match back {
                        true => below.checked_sub(1).unwrap_or(last),
                        false => below % found.len(),
                    }
                }
            },
        };
        let commit = found[next].entry().comparison_id();
        self.go_to_found(commit, true, cx);
    }

    /// Whether the commits found are listed on their own, or shown in the graph
    /// with the others faint.
    pub(crate) fn toggle_search_only(&mut self, cx: &mut Context<Self>) {
        self.search_only = !self.search_only;
        self.reveal_selected_row(cx);
        cx.notify();
    }

    /// The commits found, when they are what the column lists.
    pub(super) fn search_order(&self) -> Option<Vec<ComparisonId>> {
        let scope = self
            .search
            .as_ref()
            .filter(|scope| self.search_only && scope.is_asked())?;
        Some(
            scope
                .matches()
                .iter()
                .map(|found| found.entry().comparison_id())
                .collect(),
        )
    }

    pub(crate) fn select_search_row(&mut self, commit: ComparisonId, cx: &mut Context<Self>) {
        self.go_to_found(commit, false, cx);
    }

    /// `reveal` scrolls the list to the commit: for one stepped to, not for one
    /// pointed at.
    fn go_to_found(&mut self, commit: ComparisonId, reveal: bool, cx: &mut Context<Self>) {
        if !self
            .search
            .as_ref()
            .is_some_and(|scope| scope.holds(&commit))
        {
            return;
        }
        if let Some(scope) = self.search.as_mut() {
            scope.note(None);
        }
        self.pending_search = Some((commit, reveal));
        self.advance_pending_search(cx);
        cx.notify();
    }

    /// A commit is shown from the rows the history has read, and a search finds
    /// commits far below them: the history is read on until it holds the one
    /// chosen.
    pub(super) fn advance_pending_search(&mut self, cx: &mut Context<Self>) {
        let Some((commit, reveal)) = self.pending_search.clone() else {
            return;
        };
        let local = self.local.read(cx);
        let is_read = local
            .history_entries()
            .iter()
            .any(|entry| entry.comparison_id() == commit);
        if is_read {
            self.pending_search = None;
            self.select_comparison(commit, cx);
            if reveal {
                self.reveal_selected_row(cx);
            }
            return;
        }
        if local.has_more() {
            self.local.update(cx, |local, cx| local.read_further(cx));
            return;
        }
        self.pending_search = None;
        if let Some(scope) = self.search.as_mut() {
            scope.note(Some(format!(
                "{} is no longer in the history read from this repository. Search again.",
                commit.as_str()
            )));
        }
        cx.notify();
    }
}
