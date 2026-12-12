//! Reading a pull request's GitHub threads and replying in them.
//!
//! The extension host fetches the discussion and prepares replies; this module
//! is where the reviewer sees and decides. A thread is a card in the diff at its
//! line (`proofread_ui_discussion::thread_card`), a row in the Threads tab of the list column, and
//! the reply is written under it. Everything here is explicit:
//!
//! - A reply is a **reply**, never a finding. It has its own action ("Reply on
//!   GitHub…"), its own field, and its own words about where it goes. Writing a
//!   private finding on a thread's line sends nothing.
//! - Unsent reply text is the reviewer's private text. It is kept on this
//!   device beside the review's draft on every change, so closing the field,
//!   switching files or restarting keeps it.
//! - Nothing is posted until the reviewer has read what it says and confirmed.
//!   The confirmation leads with who posts it, on which pull request and at
//!   which line, says that posting is public and that nothing has been sent yet,
//!   and shows exactly the words, once. The account on this device, the
//!   destination in full and the request itself are a disclosure away, as the
//!   review submission panel keeps its raw request: there to check and never in
//!   the way of the decision. Only then does the host send the one request,
//!   once.
//! - What came of it is said as it is: posted, not posted and why, or not
//!   known. A failure is never shown as success, and it keeps the text.
//! - There is no way to resolve, reopen, edit or delete: Proofread does none of
//!   those.
//!
//! None of this touches coverage: reading a thread or replying marks no file.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::component::{
    button::Button,
    input::{InputEvent, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable as _, Role, Subscription, Window, div,
};
use proofread_extensions::{
    ForgeCapability, ForgeFailureKind, ForgeThreads, ForgeWrite, ReplyRefusal,
};
use proofread_review_discussion::{
    ConversationKind, Placement, SharedThread, ThreadId, ThreadLocation, ThreadSet,
};

use super::*;
use crate::replies::Replies;
use crate::scope::ReviewScope;
use proofread_clock::Clock;
use proofread_review_store::{MAX_REPLY_CHARS, ReplyAttempt};
use proofread_ui_discussion::discussion::{
    self, ReplyOutcome, ReplySettle, ShownThread, ToggleHandler, UnconfirmedReply, first_words,
};
use proofread_ui_discussion::thread_card::{self, Card, Confirmation, ReplyStage, ReplyView};
use proofread_ui_reader::detail::DetailEvent;

/// What the workspace holds about the discussion of the review on screen.
#[derive(Default)]
pub(super) struct DiscussionState {
    /// The reviewer's unsent replies of this review.
    pub(super) replies: Replies,
    /// The thread `t` last stepped to, which the reply command acts on.
    cursor: Option<ThreadId>,
    /// What became of the last reply to each thread.
    outcomes: BTreeMap<ThreadId, ReplyOutcome>,
    /// What the thread commands last said.
    notice: Option<String>,
    /// The reply field, while one is open.
    editor: Option<ReplyEditor>,
    /// Whether the open reply's confirmation shows its technical details: the
    /// account, the destination and the request it will make.
    details_open: bool,
    /// A reply waiting for an account to be connected.
    pub(super) after_account: Option<ThreadId>,
    /// What was last handed to the detail region, so an unchanged discussion
    /// costs nothing.
    pushed: Option<Signature>,
    /// Whether the detail region was last given a reply to show.
    reply_pushed: bool,
    /// Bumped by this module's own changes.
    local: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Signature {
    host: u64,
    local: u64,
    comparison: Option<ComparisonId>,
}

/// The field of one reply, while it is open.
struct ReplyEditor {
    thread: ThreadId,
    input: Entity<TextareaState>,
    problem: Option<String>,
    _subscription: Subscription,
}

/// A recorded send that was never confirmed, as the thread card says it: the
/// card reads the moment, the account and the text, not the stored record.
fn unconfirmed(attempt: &ReplyAttempt, looks_posted: bool) -> UnconfirmedReply {
    UnconfirmedReply {
        started_at: attempt.at,
        account: attempt.account.clone(),
        text: attempt.text.clone(),
        looks_posted,
    }
}

impl Proofread {
    /// The discussion as the host has it, when this review has one.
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

    /// The loaded provider that opened the review on screen, if it is by
    /// address.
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

    /// The title of the provider that opened the review, for a sentence that
    /// must name it.
    pub(super) fn opened_provider_title(&self, cx: &App) -> String {
        self.opened_provider(cx).map_or_else(
            || "The provider".to_owned(),
            |entry| entry.title().to_owned(),
        )
    }

    /// The provider to name when there may be no review open yet: the one that
    /// opened the review on screen, else the first loaded forge provider.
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

    /// Every thread of the discussion placed on the comparison on screen, in
    /// reading order: the files in their order, lines within a file, then
    /// threads that are not on this comparison.
    pub(super) fn shown_threads(&self, cx: &App) -> Option<Vec<ShownThread>> {
        let set = self.thread_set(cx)?;
        let scope = self.shown_scope(cx)?;
        let comparison = self.detail.read(cx).comparison().cloned()?;
        let replyable = self.provider_replies(cx);
        let provider = self.opened_provider_title(cx);
        // A provider that threads but does not take replies says so on every
        // thread instead of silently offering no reply.
        let reply_unsupported = self
            .opened_provider(cx)
            .filter(|entry| !entry.supports(ForgeCapability::Reply))
            .map(|entry| entry.title().to_owned());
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

    /// Whether the detail region shows a discussion other than the current one.
    pub(super) fn discussion_is_stale(&self, cx: &App) -> bool {
        self.review.discussion.pushed.as_ref() != Some(&self.discussion_signature(cx))
            || self.replies_are_stale(cx)
    }

    fn replies_are_stale(&self, cx: &App) -> bool {
        // Replies belong to the review on screen, like its draft.
        let scope = self.review_scope(cx);
        self.discussion_scope_differs(scope.as_ref())
    }

    fn discussion_scope_differs(&self, scope: Option<&ReviewScope>) -> bool {
        self.review.discussion.replies_scope() != scope
    }

    /// Why `t` and the reply command have nothing to act on, or `None` when
    /// there are threads to go to.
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

    /// Bring the detail region, and the unsent replies, up to the discussion
    /// and the review on screen.
    pub(super) fn sync_discussion(&mut self, cx: &mut Context<Self>) {
        // Nothing of the discussion or the replies changed: the reader already
        // holds what the review now says.
        if !self.discussion_is_stale(cx) {
            return;
        }
        let scope = self.review_scope(cx);
        if self.review.discussion.replies.follow(scope) {
            self.review.discussion.outcomes.clear();
            self.review.discussion.cursor = None;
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

    /// Whether a reply is being written: its field or its confirmation is open.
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

    /// Read the threads again.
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

    /// Choose a thread, which the reply command then acts on.
    pub(super) fn select_thread(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        if self.review.discussion.cursor.as_ref() != Some(id) {
            self.review.discussion.cursor = Some(id.clone());
            self.touch_discussion(cx);
        }
    }

    /// Go to the next thread, in reading order, and say which one it is. After
    /// the last it goes back to the first, and says so.
    pub(super) fn step_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A branch review and a commit have no threads: nothing happens.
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
        let next = current.map_or(0, |index| (index + 1) % shown.len());
        let wrapped = current.is_some_and(|index| next <= index);
        let target = &shown[next];
        let id = target.thread.id().clone();
        let placement = target.placement.clone();
        let place = target.place();
        self.review.discussion.cursor = Some(id);
        self.review.discussion.local += 1;
        let revealed = self
            .detail
            .update(cx, |detail, cx| detail.make_room_for_thread(&placement, cx));
        let mut note = format!(
            "{} {} of {}: {place}",
            discussion::thread_note(&self.opened_provider_title(cx)),
            next + 1,
            shown.len()
        );
        if revealed {
            self.detail_focus.focus(window, cx);
        } else {
            // It has no place in the review as pinned: the tab is where it is.
            note.push_str(". It has no place in this review's diff; it is in the Threads tab.");
            self.show_list(ColumnTab::Threads, window, cx);
        }
        if wrapped {
            note.push_str(" Back at the first thread.");
        }
        self.review.discussion.notice = Some(note);
        self.sync_discussion(cx);
    }

    /// Answer what a thread card asked for.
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
            DetailEvent::ReplyReview => self.review_reply(window, cx),
            DetailEvent::ReplyPost => self.post_reply(cx),
            DetailEvent::ReplyBack => self.back_to_reply(window, cx),
            DetailEvent::ReplyClose => self.close_reply_editor(window, cx),
            DetailEvent::ReplyConnect(id) => self.connect_for_reply(id, window, cx),
            _ => return false,
        }
        true
    }

    /// The reply asks for an account: the existing connection opens, and leads
    /// back to this reply with its text.
    fn connect_for_reply(&mut self, id: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self
            .extensions
            .read(cx)
            .forge_opened_address()
            .map(|(provider, _)| provider);
        if let Some(provider) = provider {
            self.review.discussion.after_account = Some(id.clone());
            self.open_account_dialog(provider, window, cx);
        }
    }

    /// The reviewer checked the thread and says what became of a reply whose
    /// send was never confirmed. Nothing is ever sent from here.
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
            // What the field held was settled: it is no longer open.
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

    /// Start or continue a reply in a thread: the given one, or the one `t` last
    /// went to.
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
            // One reply at a time: the other keeps its text.
            self.close_reply_editor(window, cx);
        }
        self.review.discussion.notice = None;
        self.review.discussion.cursor = Some(id.clone());
        self.review.discussion.outcomes.remove(&id);
        // The field sits under the thread: where it is drawn is where it opens.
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
            .update(cx, |detail, cx| detail.make_room_for_thread(&placement, cx));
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
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(placeholder)
                .default_value(text)
        });
        let thread = id.clone();
        let subscription =
            cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                match event {
                    // Ctrl+Enter asks to review the reply; plain Enter is a new
                    // line, and neither posts anything.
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
                }
            });
        self.review.discussion.editor = Some(ReplyEditor {
            thread: id,
            input,
            problem: None,
            _subscription: subscription,
        });
        // A reply the reviewer opens leads with who posts it and where; the
        // details of the request are there when they are asked for.
        self.review.discussion.details_open = false;
    }

    /// Put the keyboard in the reply: its text field, or its confirmation. The
    /// card may not be on screen yet, and the window lets go of a keyboard held
    /// by what is not drawn: the detail puts it back.
    fn focus_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.review.discussion.editor else {
            return;
        };
        editor.input.read(cx).focus_handle(cx).focus(window, cx);
        self.detail
            .update(cx, |detail, _| detail.expect_keyboard_in_reply());
        cx.notify();
    }

    /// What the card under the thread draws of the open reply.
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
                        // The provider's plumbing is not the reviewer's: the
                        // review is named as the header names it.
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
        // Opening and closing what the confirmation keeps behind its
        // disclosure changes only the card under the thread, which the
        // workspace hands to the detail again.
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
        let no_account = host
            .forge_opened_address()
            .is_some_and(|(id, _)| !host.forge_account_connected(&id));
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
            no_account,
            provider,
        })
    }

    /// Give the detail region, and the Threads tab, the reply as it is now.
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

    /// Ask GitHub's provider to describe the reply, so the reviewer can read it
    /// before anything is sent.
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
                // Posting is done as an account. The words are kept; the field
                // says so and links to the account dialog.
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

    /// The reviewer confirmed: the host sends the prepared reply, once.
    ///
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
                    text: self
                        .review
                        .discussion
                        .replies
                        .get(prepared.thread())
                        .unwrap_or_default()
                        .to_owned(),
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
        self.extensions
            .update(cx, |host, cx| host.confirm_forge_write(cx));
    }

    /// Go back from the confirmation to the text, sending nothing.
    fn back_to_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.discussion.details_open = false;
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        self.push_reply(cx);
        self.focus_reply(window, cx);
        window.refresh();
        cx.notify();
    }

    /// Close the field. The text stays; nothing is sent.
    fn close_reply_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.discussion.editor = None;
        self.review.discussion.details_open = false;
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        self.touch_discussion(cx);
        self.detail
            .update(cx, |detail, cx| detail.focus_diff(window, cx));
    }

    /// Take what the host learned about the reply in flight: what GitHub
    /// answered becomes what the thread says, and the card under the thread
    /// shows what the host holds now.
    pub(super) fn advance_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_host_reply(window, cx);
        self.push_reply(cx);
    }

    fn take_host_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(write) = self.extensions.read(cx).forge_write() else {
            return;
        };
        let (thread, outcome) = match write {
            ForgeWrite::Accepted { thread, .. } => (thread, ReplyOutcome::Sent),
            ForgeWrite::NotPosted { thread, why } => (thread, ReplyOutcome::NotPosted(why)),
            ForgeWrite::Unknown { thread, why } => (thread, ReplyOutcome::Unknown(why)),
            ForgeWrite::PrepareFailed { thread, failure } => {
                let message = match failure.kind() {
                    ForgeFailureKind::AccountRequired | ForgeFailureKind::AccountRejected => {
                        format!(
                            "{} Connect the account again, then review the reply.",
                            failure.message()
                        )
                    }
                    _ => failure.message().to_owned(),
                };
                (thread, ReplyOutcome::NotPrepared(message))
            }
            ForgeWrite::Confirm(_) => {
                // The confirmation owns the keyboard, so Ctrl+Shift+Enter posts
                // and Esc goes back; it is not the field's text box any more.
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
            // The forge answered and did not take it, or it never left: the
            // attempt recorded before sending was not one.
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
            self.detail
                .update(cx, |detail, cx| detail.focus_diff(window, cx));
        }
        self.review.discussion.outcomes.insert(thread, outcome);
        // The host has said all it will; clear it so the next reply is new.
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        self.touch_discussion(cx);
        if show_in_field {
            self.focus_reply(window, cx);
        }
    }

    /// Go to a thread: select it and show its place.
    fn show_thread(&mut self, id: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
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
            .update(cx, |detail, cx| detail.make_room_for_thread(&placement, cx))
        {
            self.close_narrow_list(window, cx);
            self.detail_focus.focus(window, cx);
        }
        self.sync_discussion(cx);
    }

    /// The Threads tab: every thread with its place, its comment count and its
    /// first words; choosing one goes to it in the diff. A thread with no place
    /// in the review as pinned is drawn here in full, with what it was written
    /// on, so it can be read and replied to. The states of the reading are said
    /// in words, and reading again is a control of the tab.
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
                    .px_3()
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
                let account = matches!(
                    failure.kind(),
                    ForgeFailureKind::AccountRequired | ForgeFailureKind::AccountRejected
                );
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
                let opened = self
                    .extensions
                    .read(cx)
                    .forge_opened_address()
                    .map(|(provider, _)| provider);
                rows = rows.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .px_3()
                        .pb_2()
                        .child(
                            Button::new("proofread-discussion-retry")
                                .xsmall()
                                .outline()
                                .label("Retry")
                                .accessibility_label(format!("Load the {provider} threads again"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.refresh_discussion(cx);
                                })),
                        )
                        .children(opened.filter(|_| account).map(|opened| {
                            Button::new("proofread-discussion-connect")
                                .xsmall()
                                .outline()
                                .label("Connect account…")
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.open_account_dialog(opened.clone(), window, cx);
                                }))
                        })),
                );
            }
            ForgeThreads::Loaded(set) => {
                heading = format!(
                    "{provider} threads · {}",
                    discussion::count_phrase(set.threads().len(), &provider)
                );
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
                let (placed, outdated): (Vec<&ShownThread>, Vec<&ShownThread>) = shown
                    .iter()
                    .partition(|shown| !matches!(shown.placement, Placement::Outdated));
                for shown in placed {
                    rows = rows.child(self.thread_row(shown, cx));
                }
                if !outdated.is_empty() {
                    rows = rows.child(
                        div()
                            .id("proofread-outdated-heading")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label("Outdated threads: no place in this review as pinned")
                            .px_3()
                            .pt_2()
                            .text_size(proofread_theme::SMALL)
                            .font_medium()
                            .text_color(theme.foreground)
                            .child("Outdated · no place in this review as pinned"),
                    );
                    let owner = self.review.findings.key().cloned();
                    let handlers =
                        proofread_ui_reader::detail::threads::handlers(&self.detail, owner);
                    let now = Clock::now(cx);
                    for shown in outdated {
                        let replying = self
                            .reply_view(cx.entity(), cx)
                            .filter(|reply| &reply.thread == shown.thread.id());
                        rows = rows.child(thread_card::render(
                            Card {
                                scope: "outdated-thread",
                                shown,
                                frame: thread_card::Frame::Column,
                                now,
                                unfolded: self.detail.read(cx).is_unfolded(shown.thread.id()),
                                reply: replying.as_ref(),
                                sentinel: None,
                            },
                            &handlers,
                            cx,
                        ));
                    }
                }
                if !set.conversation().is_empty() {
                    rows = rows.child(
                        div()
                            .id("proofread-conversation-heading")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label("Conversation and review summaries, read-only")
                            .px_3()
                            .pt_2()
                            .text_size(proofread_theme::SMALL)
                            .font_medium()
                            .text_color(theme.foreground)
                            .child("Conversation and review summaries · read-only, plain text"),
                    );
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
                    .px_3()
                    .py_1()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(div().min_w_0().flex_1().truncate().child(heading))
                    .child(
                        Button::new("proofread-threads-refresh")
                            .xsmall()
                            .ghost()
                            .label("Read again")
                            .accessibility_label("Read the threads again")
                            .tooltip(format!("Read the {provider} threads again"))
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

    /// A sentence of the Threads tab: what state the reading is in.
    fn threads_note(&self, id: &'static str, text: String, alert: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        div()
            .id(id)
            .role(if alert { Role::Alert } else { Role::Status })
            .test_support()
            .aria_label(text.clone())
            .px_3()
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

    /// One thread as a row of the Threads tab, with a way to it.
    fn thread_row(&self, shown: &ShownThread, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let id = shown.thread.id().clone();
        let root = shown.thread.root();
        let place = match &shown.placement {
            Placement::Line { path, line, .. } => format!("{path} · line {line}"),
            Placement::File { path } => format!("{path} · the file"),
            Placement::Outdated => match shown.thread.location() {
                ThreadLocation::Line { path, .. } | ThreadLocation::File { path } => path.clone(),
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
        let comments = match shown.thread.comments().len() {
            1 => "1 comment".to_owned(),
            count => format!("{count} comments"),
        };
        Button::new(ElementId::Name(
            format!("proofread-thread-row/{}", id.as_str()).into(),
        ))
        .ghost()
        .w_full()
        .accessibility_label(said)
        .selected(shown.selected)
        .on_click(go)
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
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
