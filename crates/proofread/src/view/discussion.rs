use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::component::{
    button::Button,
    input::{InputEvent, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable as _, Role, Subscription, Window, div,
};
use proofread_extensions::{ForgeAct, ForgeCapability, ForgeThreads, ForgeWrite, ReplyRefusal};
use proofread_review_discussion::{
    ConversationKind, Placement, SharedThread, ThreadCount, ThreadId, ThreadLocation, ThreadSet,
};
use proofread_ui_text::MarkdownField;

use super::accounts::{AccountTask, account_advice, needs_an_account};
use super::*;
use crate::replies::Replies;
use crate::scope::ReviewScope;
use proofread_clock::Clock;
use proofread_review_store::{MAX_REPLY_CHARS, ReplyAttempt};
use proofread_ui_discussion::discussion::{
    self, Notice, ReactionOffer, ReplyOutcome, ReplySettle, ShownThread, ThreadAsk, ToggleHandler,
    UnconfirmedReply, first_words,
};
use proofread_ui_discussion::thread_card::{self, Card, Confirmation, ReplyStage, ReplyView};
use proofread_ui_reader::detail::DetailEvent;

#[derive(Default)]
pub(super) struct DiscussionState {
    pub(super) replies: Replies,
    cursor: Option<ThreadId>,
    outcomes: BTreeMap<ThreadId, ReplyOutcome>,
    notice: Option<String>,
    editor: Option<ReplyEditor>,
    details_open: bool,
    /// The thread to resolve once the reply being posted in it is accepted.
    resolve_after: Option<ThreadId>,
    /// The threads whose resolve followed a reply, for the words of a refusal.
    after_reply: std::collections::BTreeSet<ThreadId>,
    pushed: Option<Signature>,
    reply_pushed: bool,
    local: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Signature {
    host: u64,
    local: u64,
    comparison: Option<ComparisonId>,
}

struct ReplyEditor {
    thread: ThreadId,
    input: Entity<TextareaState>,
    problem: Option<String>,
    also_resolve: bool,
    _subscription: Subscription,
}

fn asked_of(act: &ForgeAct) -> ThreadAsk {
    match act {
        ForgeAct::Resolve { resolved, .. } => ThreadAsk::Resolve(*resolved),
        ForgeAct::React {
            comment, key, add, ..
        } => ThreadAsk::React {
            comment: comment.clone(),
            key: key.clone(),
            add: *add,
        },
    }
}

fn act_of(thread: &ThreadId, ask: &ThreadAsk) -> Option<ForgeAct> {
    match ask {
        ThreadAsk::Resolve(resolved) => Some(ForgeAct::Resolve {
            thread: thread.clone(),
            resolved: *resolved,
        }),
        ThreadAsk::React { comment, key, add } => Some(ForgeAct::React {
            thread: thread.clone(),
            comment: comment.clone(),
            key: key.clone(),
            add: *add,
        }),
        ThreadAsk::Quote(_)
        | ThreadAsk::AlsoResolve(_)
        | ThreadAsk::Dismiss(_)
        | ThreadAsk::Connect => None,
    }
}

/// `body` as a quote, with room under it for the reply.
fn quoted(body: &str) -> String {
    let mut quote = String::new();
    for line in body.trim().lines() {
        quote.push_str(if line.trim().is_empty() { ">" } else { "> " });
        quote.push_str(line.trim_end());
        quote.push('\n');
    }
    quote.push('\n');
    quote
}

fn unconfirmed(attempt: &ReplyAttempt, looks_posted: bool) -> UnconfirmedReply {
    UnconfirmedReply {
        started_at: attempt.at,
        account: attempt.account.clone(),
        text: attempt.text.clone(),
        looks_posted,
    }
}

impl Proofread {
    pub(super) fn threads_state(&self, cx: &App) -> Option<ForgeThreads> {
        if !matches!(self.active, Some(ActiveSource::Forge { .. })) {
            return None;
        }
        self.extensions.read(cx).forge_threads()
    }

    fn thread_set(&self, cx: &App) -> Option<ThreadSet> {
        match self.threads_state(cx)? {
            ForgeThreads::Loaded(set) => Some(set),
            _ => None,
        }
    }

    fn provider_replies(&self, cx: &App) -> bool {
        self.opened_provider(cx)
            .is_some_and(|entry| entry.supports(ForgeCapability::Reply))
    }

    pub(super) fn opened_provider(
        &self,
        cx: &App,
    ) -> Option<proofread_extensions::ForgeProviderContribution> {
        let host = self.extensions.read(cx);
        let (provider, _) = host.forge_opened_address()?;
        host.forge_providers()
            .into_iter()
            .find(|entry| entry.id() == provider)
    }

    pub(super) fn opened_provider_title(&self, cx: &App) -> String {
        self.opened_provider(cx).map_or_else(
            || "The provider".to_owned(),
            |entry| entry.title().to_owned(),
        )
    }

    pub(super) fn hint_provider_title(&self, cx: &App) -> String {
        self.opened_provider(cx)
            .or_else(|| {
                self.extensions
                    .read(cx)
                    .forge_providers()
                    .into_iter()
                    .next()
            })
            .map_or_else(|| "A forge".to_owned(), |entry| entry.title().to_owned())
    }

    fn account_resolves(&self, cx: &App) -> bool {
        self.opened_provider(cx).is_some_and(|entry| {
            entry.supports(ForgeCapability::Resolve)
                && self.extensions.read(cx).forge_account_connected(entry.id())
        })
    }

    pub(super) fn shown_threads(&self, cx: &App) -> Option<Vec<ShownThread>> {
        let set = self.thread_set(cx)?;
        let scope = self.shown_scope(cx)?;
        let comparison = self.detail.read(cx).comparison().cloned()?;
        let replyable = self.provider_replies(cx);
        let provider = self.opened_provider_title(cx);
        let reply_unsupported = self
            .opened_provider(cx)
            .filter(|entry| !entry.supports(ForgeCapability::Reply))
            .map(|entry| entry.title().to_owned());
        let host = self.extensions.read(cx);
        let declared = self.opened_provider(cx);
        let resolves = self.account_resolves(cx);
        let reactions: Rc<Vec<ReactionOffer>> = Rc::new(
            declared
                .iter()
                .flat_map(|entry| entry.reactions())
                .map(|choice| ReactionOffer {
                    key: choice.key.clone(),
                    sign: choice.sign.clone(),
                    name: choice.name.clone(),
                })
                .collect(),
        );
        let pending = host.pending_forge_acts();
        let problems = host.forge_act_problems();
        let mut shown: Vec<(usize, ShownThread)> = set
            .threads()
            .iter()
            .map(|thread| {
                let placement = thread.placement(&comparison, &scope.head_revision);
                let order = match &placement {
                    Placement::Line { path, .. } | Placement::File { path } => comparison
                        .files()
                        .iter()
                        .position(|file| file.path() == path)
                        .unwrap_or(usize::MAX),
                    Placement::Outdated => usize::MAX,
                };
                let lines = lines_replaced(&comparison, &placement, thread);
                (
                    order,
                    ShownThread {
                        placement,
                        unsent: self
                            .review
                            .discussion
                            .replies
                            .get(thread.id())
                            .map(str::to_owned),
                        outcome: self.review.discussion.outcomes.get(thread.id()).cloned(),
                        unconfirmed: self.review.discussion.replies.attempt(thread.id()).map(
                            |attempt| {
                                unconfirmed(
                                    attempt,
                                    attempt.account.as_deref().is_some_and(|login| {
                                        thread.comments().iter().any(|comment| {
                                            comment.author() == login
                                                && comment.body().trim() == attempt.text.trim()
                                        })
                                    }),
                                )
                            },
                        ),
                        selected: self.review.discussion.cursor.as_ref() == Some(thread.id()),
                        replyable,
                        reply_unsupported: reply_unsupported.clone(),
                        provider: provider.clone(),
                        author: set.author().map(str::to_owned),
                        may_resolve: resolves
                            && thread.state().is_some_and(|state| state.may_change),
                        resolving: pending.iter().find_map(|act| match act {
                            ForgeAct::Resolve {
                                thread: at,
                                resolved,
                            } if at == thread.id() => Some(*resolved),
                            _ => None,
                        }),
                        reactions: reactions.clone(),
                        reacting: pending
                            .iter()
                            .filter_map(|act| match act {
                                ForgeAct::React {
                                    thread: at,
                                    comment,
                                    key,
                                    ..
                                } if at == thread.id() => Some((comment.clone(), key.clone())),
                                _ => None,
                            })
                            .collect(),
                        notices: problems
                            .iter()
                            .filter(|problem| problem.act.thread() == thread.id())
                            .map(|problem| Notice {
                                title: if problem.unknown {
                                    self.act_unknown_title(&problem.act)
                                } else {
                                    self.act_problem_title(&problem.act)
                                }
                                .to_owned(),
                                why: problem.why.clone(),
                                needs_account: problem.needs_account,
                                about: asked_of(&problem.act),
                            })
                            .collect(),
                        lines,
                        thread: thread.clone(),
                    },
                )
            })
            .collect();
        let line_of = |shown: &ShownThread| match &shown.placement {
            Placement::Line { side, line, .. } => (0, *side as u8, *line),
            Placement::File { .. } => (0, 0, 0),
            Placement::Outdated => (1, 0, 0),
        };
        // A stable sort keeps the forge's own order among equals.
        shown.sort_by_key(|(order, shown)| (*order, line_of(shown)));
        Some(shown.into_iter().map(|(_, shown)| shown).collect())
    }

    fn discussion_signature(&self, cx: &App) -> Signature {
        Signature {
            host: self.extensions.read(cx).forge_discussion_revision(),
            local: self.review.discussion.local,
            comparison: self.detail.read(cx).comparison().map(|c| c.id().clone()),
        }
    }

    pub(super) fn discussion_is_stale(&self, cx: &App) -> bool {
        self.review.discussion.pushed.as_ref() != Some(&self.discussion_signature(cx))
            || self.replies_are_stale(cx)
    }

    fn replies_are_stale(&self, cx: &App) -> bool {
        let scope = self.review_scope(cx);
        self.discussion_scope_differs(scope.as_ref())
    }

    fn discussion_scope_differs(&self, scope: Option<&ReviewScope>) -> bool {
        self.review.discussion.replies_scope() != scope
    }

    pub(super) fn threads_unavailable(&self, cx: &App) -> Option<String> {
        let provider = self.hint_provider_title(cx);
        match self.threads_state(cx) {
            None => Some(
                "A branch review and a commit have no threads: they come from a pull request."
                    .to_owned(),
            ),
            Some(ForgeThreads::Loaded(set)) if set.threads().is_empty() => {
                Some(format!("This pull request has no {provider} threads."))
            }
            Some(ForgeThreads::Loaded(_)) => None,
            Some(ForgeThreads::Loading) => {
                Some(format!("The {provider} threads are still being read."))
            }
            Some(ForgeThreads::Unsupported) => Some(format!(
                "{provider} does not supply threads, so there are none to go to."
            )),
            Some(ForgeThreads::Failed(_)) => Some(format!(
                "The {provider} threads could not be read. Read them again from the Threads tab."
            )),
        }
    }

    pub(super) fn sync_discussion(&mut self, cx: &mut Context<Self>) {
        if !self.discussion_is_stale(cx) {
            return;
        }
        let scope = self.review_scope(cx);
        if self.review.discussion.replies.follow(scope) {
            self.review.discussion.outcomes.clear();
            self.review.discussion.cursor = None;
            self.review.discussion.resolve_after = None;
            self.review.discussion.after_reply.clear();
            self.review.discussion.local += 1;
        }
        let shown = self.shown_threads(cx);
        let provider = self.opened_provider_title(cx);
        self.review.discussion.pushed = Some(self.discussion_signature(cx));
        let note = self.review.discussion.notice.clone();
        self.detail.update(cx, |detail, cx| {
            detail.set_threads(shown, provider, cx);
            detail.set_thread_note(note, cx);
        });
        self.push_reply(cx);
        cx.notify();
    }

    pub(super) fn discussion_editor_open(&self) -> bool {
        self.review.discussion.editor.is_some()
    }

    fn touch_discussion(&mut self, cx: &mut Context<Self>) {
        self.review.discussion.local += 1;
        self.sync_discussion(cx);
    }

    fn say_discussion(&mut self, notice: impl Into<String>, cx: &mut Context<Self>) {
        let notice = notice.into();
        self.review.discussion.notice = Some(notice.clone());
        self.detail
            .update(cx, |detail, cx| detail.set_thread_note(Some(notice), cx));
        cx.notify();
    }

    fn find_thread(&self, id: &ThreadId, cx: &App) -> Option<SharedThread> {
        self.thread_set(cx)?.thread(id).cloned()
    }

    pub(super) fn refresh_discussion(&mut self, cx: &mut Context<Self>) {
        if self.threads_state(cx).is_none() {
            let provider = self.hint_provider_title(cx);
            self.say_discussion(
                format!("There are no {provider} threads to read again here."),
                cx,
            );
            return;
        }
        self.extensions
            .update(cx, |host, cx| host.refresh_forge_threads(cx));
        self.review.discussion.notice = None;
        self.touch_discussion(cx);
    }

    pub(super) fn select_thread(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        self.detail
            .update(cx, |detail, cx| detail.fold_thread(id, false, cx));
        if self.review.discussion.cursor.as_ref() != Some(id) {
            self.review.discussion.cursor = Some(id.clone());
            self.touch_discussion(cx);
        }
    }

    pub(super) fn step_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.threads_state(cx) else {
            return;
        };
        let Some(shown) = self.shown_threads(cx).filter(|shown| !shown.is_empty()) else {
            let provider = self.hint_provider_title(cx);
            let note = match state {
                ForgeThreads::Loaded(_) => format!("This pull request has no {provider} threads."),
                ForgeThreads::Loading => format!("The {provider} threads are still being read."),
                ForgeThreads::Unsupported => {
                    format!("{provider} does not supply threads, so there are none to go to.")
                }
                ForgeThreads::Failed(_) => {
                    format!("The {provider} threads could not be read, so there are none to go to.")
                }
            };
            self.say_discussion(note, cx);
            return;
        };
        let current = self
            .review
            .discussion
            .cursor
            .as_ref()
            .and_then(|cursor| shown.iter().position(|item| item.thread.id() == cursor));
        // Resolved threads are passed over, also the one the reviewer is on.
        let left: Vec<usize> = (0..shown.len())
            .filter(|&index| !shown[index].thread.is_resolved())
            .collect();
        let count = ThreadCount::of(shown.iter().map(|shown| &shown.thread));
        let Some(next) = current
            .and_then(|current| left.iter().find(|&&index| index > current))
            .or(left.first())
            .copied()
        else {
            let provider = self.opened_provider_title(cx);
            self.say_discussion(
                format!(
                    "{}. They are in the Threads tab.",
                    discussion::count_phrase(count, &provider)
                ),
                cx,
            );
            return;
        };
        let wrapped = current.is_some_and(|index| next <= index);
        let position = left.iter().position(|&index| index == next).unwrap_or(0) + 1;
        let target = &shown[next];
        let id = target.thread.id().clone();
        let placement = target.placement.clone();
        let place = target.place();
        let target_id = id.clone();
        self.review.discussion.cursor = Some(id);
        self.review.discussion.local += 1;
        let revealed = self
            .detail
            .update(cx, |detail, cx| detail.reveal_thread(&placement, cx));
        self.detail
            .update(cx, |detail, cx| detail.fold_thread(&target_id, false, cx));
        let mut note = format!(
            "{} {position} of {}{}: {place}",
            discussion::thread_note(&self.opened_provider_title(cx)),
            left.len(),
            match count.unresolved {
                _ if left.len() == shown.len() => "",
                Some(_) => " unresolved",
                None => " not known to be resolved",
            },
        );
        if revealed {
            self.detail_focus.focus(window, cx);
        } else {
            note.push_str(". It has no place in this review's diff; it is in the Threads tab.");
            self.show_list(ColumnTab::Threads, window, cx);
        }
        if wrapped {
            note.push_str(" Back at the first thread.");
        }
        self.review.discussion.notice = Some(note);
        self.sync_discussion(cx);
    }

    pub(super) fn on_thread_event(
        &mut self,
        event: &DetailEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match event {
            DetailEvent::ReplyTo(id) => self.reply_to_thread(Some(id.clone()), window, cx),
            DetailEvent::SelectThread(id) => self.select_thread(id, cx),
            DetailEvent::SettleReply(id, how) => self.settle_reply(id, *how, cx),
            DetailEvent::AskedOfThread(id, ask) => self.on_thread_ask(id, ask, window, cx),
            DetailEvent::ReplyReview => self.review_reply(window, cx),
            DetailEvent::ReplyPost => self.post_reply(cx),
            DetailEvent::ReplyBack => self.back_to_reply(window, cx),
            DetailEvent::ReplyClose => self.close_reply_editor(window, cx),
            DetailEvent::ReplyConnect(id) => {
                self.open_account_of_review(AccountTask::Reply(id.clone()), window, cx);
            }
            _ => return false,
        }
        true
    }

    fn on_thread_ask(
        &mut self,
        id: &ThreadId,
        ask: &ThreadAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ask {
            ThreadAsk::Connect => {
                self.open_account_of_review(AccountTask::Act, window, cx);
            }
            ThreadAsk::Resolve(_) | ThreadAsk::React { .. }
                if self.has_no_account(cx) || self.account_is_refused(cx) =>
            {
                self.open_account_of_review(AccountTask::Act, window, cx);
            }
            ThreadAsk::Resolve(_) | ThreadAsk::React { .. } => {
                if let Some(act) = act_of(id, ask) {
                    self.review.discussion.after_reply.remove(id);
                    self.begin_act(act, cx);
                }
                // Once resolved the card folds, and its button goes.
                if matches!(ask, ThreadAsk::Resolve(true)) && !self.discussion_editor_open() {
                    self.detail.update(cx, |detail, cx| {
                        detail.take_keyboard_from_card(id, window, cx)
                    });
                }
            }
            ThreadAsk::Quote(comment) => self.quote_in_reply(id, comment, window, cx),
            ThreadAsk::AlsoResolve(also) => {
                if let Some(editor) = &mut self.review.discussion.editor
                    && &editor.thread == id
                {
                    editor.also_resolve = *also;
                }
                self.push_reply(cx);
                window.refresh();
            }
            ThreadAsk::Dismiss(about) => {
                if let Some(act) = act_of(id, about) {
                    self.extensions
                        .update(cx, |host, cx| host.dismiss_forge_act_problem(&act, cx));
                }
                self.touch_discussion(cx);
            }
        }
    }

    fn begin_act(&mut self, act: ForgeAct, cx: &mut Context<Self>) {
        let asked = self
            .extensions
            .update(cx, |host, cx| host.begin_forge_act(act.clone(), cx));
        if let Err(refusal) = asked {
            let why = match refusal {
                ReplyRefusal::AccountRequired => format!(
                    "No {} account is connected.",
                    self.opened_provider_title(cx)
                ),
                ReplyRefusal::Unavailable(why) => why,
            };
            self.say_discussion(format!("{}: {why}", self.act_problem_title(&act)), cx);
        }
        self.touch_discussion(cx);
    }

    fn act_problem_title(&self, act: &ForgeAct) -> &'static str {
        match act {
            ForgeAct::Resolve { thread, .. }
                if self.review.discussion.after_reply.contains(thread) =>
            {
                "Reply posted, but the thread was not resolved"
            }
            ForgeAct::Resolve { resolved: true, .. } => "Not resolved",
            ForgeAct::Resolve {
                resolved: false, ..
            } => "Not unresolved",
            ForgeAct::React { add: true, .. } => "Reaction not added",
            ForgeAct::React { add: false, .. } => "Reaction not taken back",
        }
    }

    fn act_unknown_title(&self, act: &ForgeAct) -> &'static str {
        match act {
            ForgeAct::Resolve { thread, .. }
                if self.review.discussion.after_reply.contains(thread) =>
            {
                "Reply posted, but it is not known whether the thread was resolved"
            }
            ForgeAct::Resolve { resolved: true, .. } => "Not known whether it was resolved",
            ForgeAct::Resolve {
                resolved: false, ..
            } => "Not known whether it was unresolved",
            ForgeAct::React { add: true, .. } => "Not known whether the reaction was added",
            ForgeAct::React { add: false, .. } => "Not known whether the reaction was taken back",
        }
    }

    fn quote_in_reply(
        &mut self,
        id: &ThreadId,
        comment: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(body) = self.find_thread(id, cx).and_then(|thread| {
            thread
                .comments()
                .iter()
                .find(|held| held.id() == comment)
                .map(|held| held.body().to_owned())
        }) else {
            return;
        };
        let write = self.extensions.read(cx).forge_write();
        if matches!(write, Some(ForgeWrite::Sending { .. })) {
            self.say_discussion(
                "A reply is being posted. Quote this once it is done.".to_owned(),
                cx,
            );
            return;
        }
        self.reply_to_thread(Some(id.clone()), window, cx);
        // What was prepared no longer says what the field does.
        if self.extensions.read(cx).forge_write().is_some_and(|write| {
            matches!(write, ForgeWrite::Confirm(_) | ForgeWrite::Preparing { .. })
        }) {
            self.back_to_reply(window, cx);
        }
        let Some(editor) = self
            .review
            .discussion
            .editor
            .as_ref()
            .filter(|editor| &editor.thread == id)
        else {
            return;
        };
        editor.input.clone().update(cx, |state, cx| {
            let value = state.value();
            let gap = match value.as_ref() {
                "" => "",
                text if text.ends_with("\n\n") => "",
                text if text.ends_with('\n') => "\n",
                _ => "\n\n",
            };
            let end = value.len();
            state.set_selected_range(end..end, cx);
            state.replace(format!("{gap}{}", quoted(&body)), window, cx);
        });
    }

    fn has_no_account(&self, cx: &App) -> bool {
        let host = self.extensions.read(cx);
        host.forge_opened_address()
            .is_some_and(|(provider, _)| !host.forge_account_connected(&provider))
    }

    /// What was said of the reply for want of an account is settled. The text
    /// is as it was, and is not sent.
    pub(super) fn return_to_reply(
        &mut self,
        thread: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &mut self.review.discussion.editor
            && editor.thread == thread
        {
            editor.problem = None;
        }
        self.reply_to_thread(Some(thread), window, cx);
    }

    fn settle_reply(&mut self, id: &ThreadId, how: ReplySettle, cx: &mut Context<Self>) {
        let provider = self.opened_provider_title(cx);
        let kept = match how {
            ReplySettle::OnForge => self.review.discussion.replies.settle_on_forge(id),
            ReplySettle::NotOnForge => self.review.discussion.replies.settle_not_on_forge(id),
            ReplySettle::Discard => self.review.discussion.replies.discard(id),
        };
        self.review.discussion.outcomes.remove(id);
        if self
            .review
            .discussion
            .editor
            .as_ref()
            .is_some_and(|editor| &editor.thread == id)
        {
            self.review.discussion.editor = None;
            self.extensions
                .update(cx, |host, cx| host.cancel_forge_write(cx));
        }
        let mut words = match how {
            ReplySettle::OnForge => format!(
                "Recorded as on {provider}, by you: Proofread could not confirm it. The \
                 text was released and nothing was sent."
            ),
            ReplySettle::NotOnForge => format!(
                "Recorded as not on {provider}, by you. The text is an unsent reply again, \
                 not sent."
            ),
            ReplySettle::Discard => "The reply was discarded. Nothing was sent.".to_owned(),
        };
        if !kept {
            words.push_str(" This could not be written to this device.");
        }
        self.say_discussion(words, cx);
        self.touch_discussion(cx);
    }

    pub(super) fn reply_to_thread(
        &mut self,
        id: Option<ThreadId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = id.or_else(|| self.review.discussion.cursor.clone()) else {
            self.say_discussion(
                format!(
                    "Choose a {} thread first: t goes to the next one.",
                    self.hint_provider_title(cx)
                ),
                cx,
            );
            return;
        };
        let Some(thread) = self.find_thread(&id, cx) else {
            self.say_discussion(
                "That thread is no longer in the pull request's threads.",
                cx,
            );
            return;
        };
        if !self.provider_replies(cx) {
            let title = self.opened_provider_title(cx);
            self.say_discussion(
                format!(
                    "{title} does not support replies from Proofread, so there is nothing to \
                     reply with here. Your findings and the diff are unaffected."
                ),
                cx,
            );
            return;
        }
        if self
            .review
            .discussion
            .editor
            .as_ref()
            .is_some_and(|editor| editor.thread == id)
        {
            self.push_reply(cx);
            self.focus_reply(window, cx);
            return;
        }
        if self.review.discussion.editor.is_some() {
            self.close_reply_editor(window, cx);
        }
        self.leave_page(window, cx);
        self.review.discussion.notice = None;
        self.review.discussion.cursor = Some(id.clone());
        self.review.discussion.outcomes.remove(&id);
        let placement = self
            .detail
            .read(cx)
            .comparison()
            .zip(self.shown_scope(cx))
            .map_or(Placement::Outdated, |(comparison, scope)| {
                thread.placement(comparison, &scope.head_revision)
            });
        let placed = self
            .detail
            .update(cx, |detail, cx| detail.reveal_thread(&placement, cx));
        if !placed {
            self.show_list(ColumnTab::Threads, window, cx);
        }
        self.open_reply_editor(id, window, cx);
        self.touch_discussion(cx);
        self.focus_reply(window, cx);
    }

    fn open_reply_editor(&mut self, id: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .review
            .discussion
            .replies
            .get(&id)
            .unwrap_or_default()
            .to_owned();
        let placeholder = format!(
            "Your reply to this {} thread",
            self.opened_provider_title(cx)
        );
        let input = MarkdownField::state(placeholder, text, window, cx);
        let thread = id.clone();
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |this, input, event, window, cx| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.review_reply(window, cx),
                InputEvent::Change => {
                    let typed = input.read(cx).value().to_string();
                    if !this.review.discussion.replies.set(&thread, &typed) {
                        this.review.discussion.notice = Some(
                            "This reply could not be kept on this device. It stays in the \
                                 field for this session."
                                .to_owned(),
                        );
                    }
                    if let Some(editor) = &mut this.review.discussion.editor {
                        editor.problem = None;
                    }
                    this.review.discussion.local += 1;
                    this.push_reply(cx);
                    window.refresh();
                    cx.notify();
                }
                _ => {}
            },
        );
        self.review.discussion.editor = Some(ReplyEditor {
            thread: id,
            input,
            problem: None,
            also_resolve: false,
            _subscription: subscription,
        });
        self.review.discussion.details_open = false;
    }

    /// The card may not be on screen yet, and the window lets go of a keyboard
    /// held by what is not drawn: the detail puts it back.
    pub(super) fn focus_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.review.discussion.editor else {
            return;
        };
        editor.input.read(cx).focus_handle(cx).focus(window, cx);
        self.detail
            .update(cx, |detail, _| detail.expect_keyboard_in_reply());
        cx.notify();
    }

    fn reply_view(&self, this: Entity<Self>, cx: &App) -> Option<ReplyView> {
        let editor = self.review.discussion.editor.as_ref()?;
        let thread = editor.thread.clone();
        let provider = self.opened_provider_title(cx);
        let host = self.extensions.read(cx);
        let write = host.forge_write().filter(|write| write.thread() == &thread);
        let shown = match host.forge_threads() {
            Some(ForgeThreads::Loaded(set)) => set.thread(&thread).cloned(),
            _ => None,
        };
        let (repository, title) = host
            .forge_reviews()
            .and_then(|reviews| {
                reviews.reviews().first().map(|review| {
                    (
                        super::review_header::forge_review_name(review.metadata()),
                        review.metadata().title().to_owned(),
                    )
                })
            })
            .unwrap_or_default();
        let placement = shown.as_ref().map(|found| {
            self.detail
                .read(cx)
                .comparison()
                .zip(self.shown_scope(cx))
                .map_or(Placement::Outdated, |(comparison, scope)| {
                    found.placement(comparison, &scope.head_revision)
                })
        });
        let place = shown
            .as_ref()
            .zip(placement.as_ref())
            .map_or_else(String::new, |(found, placement)| {
                discussion::place_words(found, placement)
            });
        let place_short = shown
            .as_ref()
            .zip(placement.as_ref())
            .map_or_else(String::new, |(found, placement)| {
                discussion::place_short(found, placement)
            });
        let started_by = shown
            .as_ref()
            .map(|found| {
                format!(
                    "started by {}: “{}”",
                    found.root().author(),
                    first_words(found.root().body(), 60)
                )
            })
            .unwrap_or_default();
        let destination = format!("{repository} “{title}” · the thread on {place}, {started_by}");
        let details: ToggleHandler = {
            let this = this.downgrade();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                if let Some(this) = this.upgrade() {
                    this.update(cx, |this, cx| {
                        this.review.discussion.details_open = !this.review.discussion.details_open;
                        this.push_reply(cx);
                    });
                }
                window.refresh();
            })
        };
        let stage = match write {
            Some(ForgeWrite::Confirm(prepared)) => ReplyStage::Confirm(Confirmation {
                account: prepared.account().unwrap_or_default().to_owned(),
                request: format!(
                    "Request: {} {}{} — {}",
                    prepared.method(),
                    prepared.api(),
                    prepared.path(),
                    prepared.destination()
                ),
                text: prepared.text().to_owned(),
            }),
            Some(ForgeWrite::Preparing { .. }) => ReplyStage::Working(format!(
                "Preparing the reply with {provider}. Nothing has been sent."
            )),
            Some(ForgeWrite::Sending { .. }) => ReplyStage::Working(format!(
                "Posting the reply to {provider}… do not close the window."
            )),
            _ => ReplyStage::Writing {
                problem: editor.problem.clone(),
            },
        };
        let account_problem = if self.has_no_account(cx) {
            Some(format!("No {provider} account is connected"))
        } else if self.account_is_refused(cx) {
            Some(format!(
                "{provider} no longer accepts the connected account"
            ))
        } else {
            None
        };
        Some(ReplyView {
            thread: thread.clone(),
            input: editor.input.clone(),
            stage,
            focus: self.review.reply_focus.clone(),
            subject: repository,
            place: place_short,
            destination,
            details_open: self.review.discussion.details_open,
            details,
            warning: self
                .review
                .discussion
                .replies
                .attempt(&thread)
                .map(|attempt| unconfirmed(attempt, false).warning(&provider)),
            account_problem,
            also_resolve: self
                .find_thread(&thread, cx)
                .filter(|found| {
                    found
                        .state()
                        .is_some_and(|state| state.may_change && !state.resolved)
                        && self.account_resolves(cx)
                })
                .map(|_| editor.also_resolve),
            provider,
        })
    }

    fn push_reply(&mut self, cx: &mut Context<Self>) {
        let view = self.reply_view(cx.entity(), cx);
        if view.is_none() && !self.review.discussion.reply_pushed {
            return;
        }
        self.review.discussion.reply_pushed = view.is_some();
        self.detail
            .update(cx, |detail, cx| detail.set_reply(view, cx));
        cx.notify();
    }

    fn review_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.review.discussion.editor else {
            return;
        };
        let thread = editor.thread.clone();
        let text = editor.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.set_reply_problem("Write something first, or close the field.", cx);
            return;
        }
        if text.chars().count() > MAX_REPLY_CHARS {
            self.set_reply_problem("This reply is too long to post.", cx);
            return;
        }
        if self.extensions.read(cx).forge_write().is_some_and(|write| {
            matches!(
                write,
                ForgeWrite::Preparing { .. } | ForgeWrite::Sending { .. } | ForgeWrite::Confirm(_)
            )
        }) {
            return;
        }
        self.review.discussion.replies.set(&thread, &text);
        let Some(root) = self
            .find_thread(&thread, cx)
            .map(|found| found.root().id().to_owned())
        else {
            self.set_reply_problem(
                "That thread is no longer in the pull request's threads.",
                cx,
            );
            return;
        };
        let asked = self.extensions.update(cx, |host, cx| {
            host.prepare_forge_reply(&thread, &root, &text, cx)
        });
        match asked {
            Ok(()) => {
                self.review.discussion.outcomes.remove(&thread);
                self.touch_discussion(cx);
            }
            Err(ReplyRefusal::AccountRequired) => {
                let provider = self.opened_provider_title(cx);
                self.set_reply_problem(
                    &format!(
                        "No {provider} account is connected, so this reply cannot be posted. \
                         Connect one, then review the reply."
                    ),
                    cx,
                );
            }
            Err(ReplyRefusal::Unavailable(why)) => {
                self.set_reply_problem(&why, cx);
            }
        }
        let _ = window;
    }

    fn set_reply_problem(&mut self, problem: &str, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.review.discussion.editor {
            editor.problem = Some(problem.to_owned());
        }
        self.push_reply(cx);
        cx.notify();
    }

    /// Before the request leaves, the attempt is written beside the reply, so a
    /// restart, a lost answer or a crash all leave the reply marked as possibly
    /// sent. A send that cannot be recorded is not made.
    fn post_reply(&mut self, cx: &mut Context<Self>) {
        let attempt = match self.extensions.read(cx).forge_write() {
            Some(ForgeWrite::Confirm(prepared)) => Some((
                prepared.thread().clone(),
                ReplyAttempt {
                    at: proofread_clock::now(),
                    account: prepared.account().map(str::to_owned),
                    text: prepared.text().to_owned(),
                },
            )),
            _ => None,
        };
        if let Some((thread, attempt)) = attempt
            && !self
                .review
                .discussion
                .replies
                .begin_attempt(&thread, attempt)
        {
            self.extensions
                .update(cx, |host, cx| host.cancel_forge_write(cx));
            self.set_reply_problem(
                "This attempt could not be recorded on this device, so nothing was sent. Your \
                 text is kept.",
                cx,
            );
            return;
        }
        self.review.discussion.resolve_after = self
            .reply_view(cx.entity(), cx)
            .filter(|reply| reply.also_resolve == Some(true))
            .map(|reply| reply.thread);
        self.extensions
            .update(cx, |host, cx| host.confirm_forge_write(cx));
    }

    fn back_to_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.discussion.details_open = false;
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        self.push_reply(cx);
        self.focus_reply(window, cx);
        window.refresh();
        cx.notify();
    }

    fn close_reply_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.discussion.editor = None;
        self.review.discussion.details_open = false;
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        self.touch_discussion(cx);
        self.focus_after_reply(window, cx);
    }

    /// The reply's field is gone. A list open over the diff would close if the
    /// diff took the keyboard, and the reply's thread with it.
    fn focus_after_reply(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.narrow_list {
            self.history_focus.focus(window, cx);
        } else {
            self.detail
                .update(cx, |detail, cx| detail.focus_diff(window, cx));
        }
    }

    pub(super) fn advance_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_host_reply(window, cx);
        self.push_reply(cx);
    }

    fn take_host_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(write) = self.extensions.read(cx).forge_write() else {
            self.review.discussion.details_open = false;
            return;
        };
        let (thread, outcome) = match write {
            ForgeWrite::Accepted { thread, .. } => (thread, ReplyOutcome::Sent),
            ForgeWrite::NotPosted { thread, why } => (thread, ReplyOutcome::NotPosted(why)),
            ForgeWrite::Unknown { thread, why } => (thread, ReplyOutcome::Unknown(why)),
            ForgeWrite::PrepareFailed { thread, failure } => {
                let message = if needs_an_account(&failure) {
                    format!(
                        "{} {} Then review the reply.",
                        failure.message(),
                        account_advice(&failure)
                    )
                } else {
                    failure.message().to_owned()
                };
                (thread, ReplyOutcome::NotPrepared(message))
            }
            ForgeWrite::Confirm(_) => {
                if !self.review.reply_focus.contains_focused(window, cx) {
                    self.review.reply_focus.focus(window, cx);
                }
                self.detail
                    .update(cx, |detail, _| detail.expect_keyboard_in_reply());
                return;
            }
            ForgeWrite::Preparing { .. } | ForgeWrite::Sending { .. } => return,
        };
        let sent = outcome == ReplyOutcome::Sent;
        if sent {
            self.review.discussion.replies.clear(&thread);
        } else if !matches!(outcome, ReplyOutcome::Unknown(_)) {
            self.review.discussion.replies.forget_attempt(&thread);
        }
        let in_field = self
            .review
            .discussion
            .editor
            .as_ref()
            .is_some_and(|editor| editor.thread == thread);
        let show_in_field = !sent && in_field;
        if show_in_field {
            let words = outcome.words(&self.opened_provider_title(cx));
            if let Some(editor) = &mut self.review.discussion.editor {
                editor.problem = Some(words);
            }
        }
        if sent && in_field {
            self.review.discussion.editor = None;
            self.focus_after_reply(window, cx);
        }
        self.review
            .discussion
            .outcomes
            .insert(thread.clone(), outcome);
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        let resolve = self
            .review
            .discussion
            .resolve_after
            .take_if(|after| *after == thread);
        if sent && resolve.is_some() {
            self.review.discussion.after_reply.insert(thread.clone());
            self.begin_act(
                ForgeAct::Resolve {
                    thread,
                    resolved: true,
                },
                cx,
            );
        }
        self.touch_discussion(cx);
        if show_in_field {
            self.focus_reply(window, cx);
        }
    }

    fn show_thread(&mut self, id: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_page(window, cx);
        self.detail
            .update(cx, |detail, cx| detail.fold_thread(id, false, cx));
        self.review.discussion.cursor = Some(id.clone());
        self.review.discussion.local += 1;
        let placement = self
            .shown_threads(cx)
            .and_then(|shown| {
                shown
                    .into_iter()
                    .find(|shown| shown.thread.id() == id)
                    .map(|shown| shown.placement)
            })
            .unwrap_or(Placement::Outdated);
        if self
            .detail
            .update(cx, |detail, cx| detail.reveal_thread(&placement, cx))
        {
            self.close_narrow_list(window, cx);
            self.detail_focus.focus(window, cx);
        }
        self.sync_discussion(cx);
    }

    pub(super) fn threads_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.threads_state(cx) else {
            return self.threads_note(
                "proofread-threads-none",
                "A local branch review is not on a forge, so it has no threads.".to_owned(),
                false,
                cx,
            );
        };
        let provider = self.opened_provider_title(cx);
        let theme = cx.theme();
        let reply = self.reply_view(cx.entity(), cx);
        let mut rows = div().flex().flex_col().min_w_0();
        let mut heading = format!("{provider} threads");
        match &state {
            ForgeThreads::Loading => {
                rows = rows.child(
                    super::loading::busy_line(
                        "proofread-discussion-loading",
                        format!("Loading the {provider} threads"),
                        cx,
                    )
                    .px(proofread_theme::INSET)
                    .py_2(),
                );
            }
            ForgeThreads::Unsupported => {
                rows = rows.child(self.threads_note(
                    "proofread-discussion-unsupported",
                    format!(
                        "{provider} does not support reading a pull request's threads, so none \
                         are shown. The diff is unaffected."
                    ),
                    false,
                    cx,
                ));
            }
            ForgeThreads::Failed(failure) => {
                let account = needs_an_account(failure);
                rows = rows.child(self.threads_note(
                    "proofread-discussion-failed",
                    format!(
                        "The {provider} threads could not be loaded: {} The diff is \
                         unaffected.",
                        failure.message()
                    ),
                    true,
                    cx,
                ));
                rows = rows.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .px(proofread_theme::INSET)
                        .pb_2()
                        .child(
                            Button::new("proofread-discussion-retry")
                                .small()
                                .outline()
                                .label("Retry")
                                .accessibility_label(format!("Load the {provider} threads again"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.refresh_discussion(cx);
                                })),
                        )
                        .children(account.then(|| {
                            Button::new("proofread-discussion-connect")
                                .small()
                                .outline()
                                .label("Connect account…")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.open_account_of_review(AccountTask::Threads, window, cx);
                                }))
                        })),
                );
            }
            ForgeThreads::Loaded(set) => {
                heading = discussion::count_phrase(ThreadCount::of(set.threads()), &provider);
                if set.truncated().any() {
                    let cut = set.truncated();
                    let mut parts = Vec::new();
                    if cut.threads {
                        parts.push("review-comment threads");
                    }
                    if cut.conversation {
                        parts.push("conversation comments");
                    }
                    if cut.summaries {
                        parts.push("review summaries");
                    }
                    rows = rows.child(self.threads_note(
                        "proofread-discussion-truncated",
                        format!(
                            "Only some of the {provider} threads are shown: the {} were cut \
                             off at Proofread's limit. The rest is on {provider}.",
                            parts.join(", ")
                        ),
                        true,
                        cx,
                    ));
                }
                if set.is_empty() {
                    rows = rows.child(self.threads_note(
                        "proofread-discussion-empty",
                        "No one has commented on this pull request yet.".to_owned(),
                        false,
                        cx,
                    ));
                }
                let shown = self.shown_threads(cx).unwrap_or_default();
                let groups: [(&str, &str, Vec<&ShownThread>); 3] = [
                    ("unresolved", "Unresolved", Some(false)),
                    ("not-known", "Not known whether resolved", None),
                    ("resolved", "Resolved", Some(true)),
                ]
                .map(|(key, name, resolved)| {
                    let here = shown
                        .iter()
                        .filter(|shown| {
                            shown.thread.state().map(|state| state.resolved) == resolved
                        })
                        .collect();
                    (key, name, here)
                });
                let any_known = shown.iter().any(|shown| shown.thread.state().is_some());
                let owner = self.review.findings.key().cloned();
                let handlers = proofread_ui_reader::detail::threads::handlers(&self.detail, owner);
                for (key, name, here) in groups {
                    if here.is_empty() {
                        continue;
                    }
                    if any_known {
                        let words = format!("{name} · {}", here.len());
                        rows = rows.child(group_heading(
                            format!("proofread-threads-{key}"),
                            words.clone(),
                            words,
                            theme.foreground,
                        ));
                    }
                    // One with no place in the diff stays a compact row until
                    // chosen, being replied to, or carrying a notice; it goes
                    // after the others of its group.
                    let (placed, outdated): (Vec<&ShownThread>, Vec<&ShownThread>) = here
                        .into_iter()
                        .partition(|shown| !matches!(shown.placement, Placement::Outdated));
                    for shown in placed {
                        rows = rows.child(self.thread_row(shown, cx));
                    }
                    for shown in outdated {
                        let replying = reply
                            .as_ref()
                            .filter(|reply| &reply.thread == shown.thread.id());
                        if shown.selected || replying.is_some() || shown.needs_eyes() {
                            rows = rows.child(self.outdated_card(shown, replying, &handlers, cx));
                        } else {
                            rows = rows.child(self.thread_row(shown, cx));
                        }
                    }
                }
                if !set.conversation().is_empty() {
                    rows = rows.child(group_heading(
                        "proofread-conversation-heading".to_owned(),
                        "Conversation and review summaries, read-only".to_owned(),
                        "Conversation and review summaries · read-only, plain text".to_owned(),
                        theme.foreground,
                    ));
                    for (index, item) in set.conversation().iter().enumerate() {
                        let _ = matches!(item.kind(), ConversationKind::Comment);
                        rows = rows.child(discussion::conversation_row(item, index, cx));
                    }
                }
            }
        }
        div()
            .id("proofread-threads-tab")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("proofread-threads-heading")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(heading.clone())
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(proofread_theme::INSET)
                    .py_1()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(div().min_w_0().flex_1().truncate().child(heading))
                    .child(
                        Button::new("proofread-threads-refresh")
                            .small()
                            .ghost()
                            .label("Refresh")
                            .accessibility_label("Refresh threads")
                            .tooltip(format!("Refresh the {provider} threads"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.refresh_discussion(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("proofread-threads-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(rows),
            )
            .into_any_element()
    }

    fn outdated_card(
        &self,
        shown: &ShownThread,
        reply: Option<&ReplyView>,
        handlers: &thread_card::Handlers,
        cx: &Context<Self>,
    ) -> AnyElement {
        let detail = self.detail.read(cx);
        thread_card::render(
            Card {
                scope: "outdated-thread",
                shown,
                frame: thread_card::Frame::Column,
                now: Clock::now(cx),
                folded: detail.is_folded(shown.thread.id()),
                unfolded: detail.is_unfolded(shown.thread.id()),
                reply,
                sentinel: None,
            },
            handlers,
            cx,
        )
    }

    fn threads_note(&self, id: &'static str, text: String, alert: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        div()
            .id(id)
            .role(if alert { Role::Alert } else { Role::Status })
            .test_support()
            .aria_label(text.clone())
            .px(proofread_theme::INSET)
            .py_2()
            .text_size(proofread_theme::SMALL)
            .text_color(if alert {
                theme.danger
            } else {
                theme.muted_foreground
            })
            .whitespace_normal()
            .child(text)
            .into_any_element()
    }

    fn thread_row(&self, shown: &ShownThread, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let id = shown.thread.id().clone();
        let root = shown.thread.root();
        let place = match &shown.placement {
            Placement::Line {
                path,
                start: Some(start),
                line,
                ..
            } => format!("{path} · lines {start}–{line}"),
            Placement::Line { path, line, .. } => format!("{path} · line {line}"),
            Placement::File { path } => format!("{path} · the file"),
            Placement::Outdated => match shown.thread.location() {
                ThreadLocation::Line { path, .. } | ThreadLocation::File { path } => {
                    format!("{path} · outdated")
                }
            },
        };
        let said = format!(
            "{} · {} · {}: {}",
            discussion::heading(shown),
            shown.place(),
            root.author(),
            first_words(root.body(), 80)
        );
        let go = {
            let id = id.clone();
            // The review this row was drawn for. A stale click names a thread
            // of that review, which another review on screen can have too.
            let owner = self.review.findings.key().cloned();
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                if this.owns_draft(owner.as_ref()) {
                    this.show_thread(&id, window, cx);
                }
            })
        };
        let comments = discussion::comment_count(&shown.thread);
        Button::new(ElementId::Name(
            format!("proofread-thread-row/{}", id.as_str()).into(),
        ))
        .ghost()
        .w_full()
        // Two lines, where the Kit's button is one line high. Its border stands
        // inside the inset.
        .h(proofread_theme::at_base(46.))
        .px(rems(
            proofread_theme::INSET.0 - proofread_theme::at_base(1.).0,
        ))
        .rounded_none()
        .accessibility_label(said)
        .selected(shown.selected)
        .when(shown.selected, |row| row.bg(theme.list_active))
        .on_click(go)
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .min_w_0()
                .w_full()
                .text_size(proofread_theme::SMALL)
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_medium()
                                .child(place),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme.muted_foreground)
                                .child(comments),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .w_full()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "{}: {}",
                            root.author(),
                            first_words(root.body(), 80)
                        )),
                ),
        )
        .into_any_element()
    }
}

fn group_heading(id: String, said: String, words: String, color: gpui_kit::Hsla) -> AnyElement {
    div()
        .id(ElementId::Name(id.into()))
        .role(Role::Heading)
        .test_support()
        .aria_label(said)
        .px(proofread_theme::INSET)
        .pt_2()
        .pb_1()
        .text_size(proofread_theme::SMALL)
        .font_medium()
        .text_color(color)
        .child(words)
        .into_any_element()
}

/// The lines a suggestion in the thread would replace, where one is made.
fn lines_replaced(
    comparison: &proofread_comparison::Comparison,
    placement: &Placement,
    thread: &SharedThread,
) -> Option<Rc<Vec<String>>> {
    let Placement::Line {
        path,
        side,
        start,
        line,
    } = placement
    else {
        return None;
    };
    if !thread
        .comments()
        .iter()
        .any(|comment| comment.body().contains("suggestion"))
    {
        return None;
    }
    let file = comparison.files().iter().find(|file| file.path() == path)?;
    let side = match side {
        proofread_comparison::Side::Original => file.original(),
        proofread_comparison::Side::Modified => file.modified(),
    };
    let proofread_comparison::Content::Text(text) = side.version()?.content() else {
        return None;
    };
    let first = start.unwrap_or(*line).checked_sub(1)?;
    let lines: Vec<String> = text
        .lines()
        .skip(first)
        .take(line.checked_sub(first)?)
        .map(str::to_owned)
        .collect();
    (lines.len() == line - first).then(|| Rc::new(lines))
}

impl DiscussionState {
    pub(super) fn store(&self) -> Option<proofread_review_store::DraftStore> {
        self.replies.store()
    }

    pub(super) fn with_store(store: Option<proofread_review_store::DraftStore>) -> Self {
        Self {
            replies: Replies::with_store(store),
            ..Self::default()
        }
    }

    fn replies_scope(&self) -> Option<&ReviewScope> {
        self.replies.scope()
    }
}
