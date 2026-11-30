//! Reading a pull request's GitHub discussion and replying in its threads.
//!
//! The extension host fetches the discussion and prepares replies; this module
//! is where the reviewer sees and decides. Everything here is explicit:
//!
//! - A reply is a **reply**, never a finding. It has its own action ("Reply in
//!   this thread on GitHub"), its own editor, and its own words about where it
//!   goes. Writing a private finding on a thread's line sends nothing.
//! - Unsent reply text is the reviewer's private text. It is kept on this
//!   device beside the review's draft on every change, so closing the editor,
//!   switching files or restarting keeps it.
//! - Nothing is posted until the reviewer has read the destination, the account
//!   and the exact text, and confirmed. Only then does the host send the one
//!   request, once.
//! - What came of it is said as it is: posted, not posted and why, or not
//!   known. A failure is never shown as success, and it keeps the text.
//! - There is no way to resolve, reopen, edit or delete: Proofread does none of
//!   those.
//!
//! None of this touches coverage: reading a thread or replying marks no file.

use std::collections::BTreeMap;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dialog::Dialog,
    input::{InputEvent, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, rems,
};
use proofread_extensions::{
    ForgeCapability, ForgeFailureKind, ForgeThreads, ForgeWrite, PreparedReply, ReplyRefusal,
};
use proofread_review::{ConversationKind, Placement, SharedThread, ThreadId, ThreadSet};

use super::*;
use crate::detail::DetailEvent;
use crate::discussion::{
    self, Replies, ReplyOutcome, ReplySettle, SettleHandler, ShownThread, ThreadHandler,
    UnconfirmedReply, first_words,
};
use crate::drafts::MAX_REPLY_CHARS;
use crate::findings::ReviewScope;

/// What the workspace holds about the discussion of the review on screen.
#[derive(Default)]
pub(super) struct DiscussionState {
    /// The reviewer's unsent replies of this review.
    pub(super) replies: Replies,
    /// The thread the thread commands act on.
    cursor: Option<ThreadId>,
    panel_open: bool,
    /// What became of the last reply to each thread.
    outcomes: BTreeMap<ThreadId, ReplyOutcome>,
    /// What the commands last said.
    notice: Option<String>,
    /// The reply editor, while one is open.
    editor: Option<ReplyEditor>,
    /// A reply waiting for an account to be connected.
    pub(super) after_account: Option<ThreadId>,
    /// What was last handed to the detail region, so an unchanged discussion
    /// costs nothing.
    pushed: Option<Signature>,
    /// Bumped by this module's own changes.
    local: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Signature {
    host: u64,
    local: u64,
    comparison: Option<ComparisonId>,
}

/// The editor of one reply, while it is open.
struct ReplyEditor {
    thread: ThreadId,
    input: Entity<TextareaState>,
    problem: Option<String>,
    _subscription: Subscription,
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
                            |attempt| UnconfirmedReply {
                                looks_posted: attempt.account.as_deref().is_some_and(|login| {
                                    thread.comments().iter().any(|comment| {
                                        comment.author() == login
                                            && comment.body().trim() == attempt.text.trim()
                                    })
                                }),
                                attempt: attempt.clone(),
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

    /// Bring the detail region, and the unsent replies, up to the discussion
    /// and the review on screen.
    pub(super) fn sync_discussion(&mut self, cx: &mut Context<Self>) {
        let scope = self.review_scope(cx);
        if self.review.discussion.replies.follow(scope) {
            self.review.discussion.outcomes.clear();
            self.review.discussion.cursor = None;
            self.review.discussion.local += 1;
        }
        let shown = self.shown_threads(cx);
        let provider = self.opened_provider_title(cx);
        self.review.discussion.pushed = Some(self.discussion_signature(cx));
        self.detail
            .update(cx, |detail, cx| detail.set_threads(shown, provider, cx));
        cx.notify();
    }

    /// Whether a reply is being written.
    pub(super) fn discussion_editor_open(&self) -> bool {
        self.review.discussion.editor.is_some()
    }

    fn touch_discussion(&mut self, cx: &mut Context<Self>) {
        self.review.discussion.local += 1;
        self.sync_discussion(cx);
    }

    fn say_discussion(&mut self, notice: impl Into<String>, cx: &mut Context<Self>) {
        self.review.discussion.notice = Some(notice.into());
        cx.notify();
    }

    fn find_thread(&self, id: &ThreadId, cx: &App) -> Option<SharedThread> {
        self.thread_set(cx)?.thread(id).cloned()
    }

    /// Show or hide the discussion.
    ///
    /// The discussion is read in its own dialog, not in a strip of the pane: it
    /// can be long, and the diff keeps all the height it has.
    pub(super) fn toggle_discussion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.threads_state(cx).is_none() {
            self.say_discussion(
                format!(
                    "A pull request opened from {} has a discussion. Open one first.",
                    self.hint_provider_title(cx)
                ),
                cx,
            );
            return;
        }
        if self.review.discussion.panel_open {
            if self.review.discussion.editor.is_none() {
                self.review.discussion.panel_open = false;
                window.close_dialog(cx);
                self.detail_focus.focus(window, cx);
                cx.notify();
            }
            return;
        }
        self.open_discussion(window, cx);
    }

    fn open_discussion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.discussion.panel_open {
            return;
        }
        self.review.discussion.panel_open = true;
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| {
                this.render_discussion_dialog(view, dialog, cx)
            })
        });
        cx.notify();
    }

    /// Read the discussion again.
    pub(super) fn refresh_discussion(&mut self, cx: &mut Context<Self>) {
        if self.threads_state(cx).is_none() {
            let provider = self.hint_provider_title(cx);
            self.say_discussion(
                format!("There is no {provider} discussion to refresh here."),
                cx,
            );
            return;
        }
        self.extensions
            .update(cx, |host, cx| host.refresh_forge_threads(cx));
        self.review.discussion.notice = None;
        self.touch_discussion(cx);
    }

    /// Choose a thread, which the thread commands then act on.
    pub(super) fn select_thread(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        if self.review.discussion.cursor.as_ref() != Some(id) {
            self.review.discussion.cursor = Some(id.clone());
            self.touch_discussion(cx);
        }
    }

    /// Select the next or previous thread and show where it is.
    pub(super) fn step_thread(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.shown_threads(cx).filter(|shown| !shown.is_empty()) else {
            let provider = self.hint_provider_title(cx);
            let note = match self.threads_state(cx) {
                Some(ForgeThreads::Loaded(_)) => {
                    format!("This pull request has no {provider} threads.")
                }
                Some(ForgeThreads::Loading) => {
                    format!("The {provider} discussion is still loading.")
                }
                Some(ForgeThreads::Unsupported) => {
                    "This provider does not supply a discussion, so there are no threads."
                        .to_owned()
                }
                Some(ForgeThreads::Failed(_)) => format!(
                    "The {provider} discussion could not be loaded, so there are no threads to \
                     step to."
                ),
                None => {
                    format!("A pull request opened from {provider} has threads. Open one first.")
                }
            };
            self.say_discussion(&note, cx);
            return;
        };
        let current = self
            .review
            .discussion
            .cursor
            .as_ref()
            .and_then(|cursor| shown.iter().position(|item| item.thread.id() == cursor));
        let count = shown.len() as isize;
        let next = match current {
            Some(index) => (index as isize + delta).rem_euclid(count),
            None if delta >= 0 => 0,
            None => count - 1,
        } as usize;
        let target = &shown[next];
        let id = target.thread.id().clone();
        let placement = target.placement.clone();
        let place = target.place();
        self.review.discussion.cursor = Some(id);
        self.review.discussion.local += 1;
        let revealed = self
            .detail
            .update(cx, |detail, cx| detail.reveal_thread(&placement, cx));
        if revealed {
            self.detail_focus.focus(window, cx);
        } else {
            // Not on this comparison: the discussion is where it is.
            self.open_discussion(window, cx);
        }
        self.review.discussion.notice = Some(format!(
            "{} {} of {}: {place}",
            discussion::thread_note(&self.opened_provider_title(cx)),
            next + 1,
            shown.len()
        ));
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
            _ => return false,
        }
        true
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
        let mut words = match how {
            ReplySettle::OnForge => format!(
                "Recorded as on {provider}, by you: Proofread could not confirm it. The private \
                 text was released and nothing was sent."
            ),
            ReplySettle::NotOnForge => format!(
                "Recorded as not on {provider}, by you. The text is an unsent reply again, \
                 private to this device."
            ),
            ReplySettle::Discard => "The reply was discarded. Nothing was sent.".to_owned(),
        };
        if !kept {
            words.push_str(" This could not be written to this device.");
        }
        self.say_discussion(words, cx);
        self.touch_discussion(cx);
    }

    /// Start or continue a reply in a thread: the given one, or the selected
    /// one.
    pub(super) fn reply_to_thread(
        &mut self,
        id: Option<ThreadId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = id.or_else(|| self.review.discussion.cursor.clone()) else {
            let provider = self.hint_provider_title(cx);
            self.say_discussion(
                format!("Choose a {provider} thread first: Ctrl+Alt+N selects the next one."),
                cx,
            );
            return;
        };
        if self.find_thread(&id, cx).is_none() {
            self.say_discussion("That thread is no longer in the discussion.", cx);
            return;
        }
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
        self.review.discussion.notice = None;
        self.review.discussion.cursor = Some(id.clone());
        self.review.discussion.outcomes.remove(&id);
        self.open_reply_editor(id, window, cx);
        self.touch_discussion(cx);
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
                            "This reply could not be kept on this device. It stays in the editor \
                             for this session."
                                .to_owned(),
                        );
                        }
                        if let Some(editor) = &mut this.review.discussion.editor {
                            editor.problem = None;
                        }
                        this.review.discussion.local += 1;
                        window.refresh();
                        cx.notify();
                    }
                    _ => {}
                }
            });
        self.review.discussion.editor = Some(ReplyEditor {
            thread: id,
            input: input.clone(),
            problem: None,
            _subscription: subscription,
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_reply_editor(view, dialog, cx))
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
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
            self.set_reply_problem("Write something first, or close the editor.", window, cx);
            return;
        }
        if text.chars().count() > MAX_REPLY_CHARS {
            self.set_reply_problem("This reply is too long to post.", window, cx);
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
            self.set_reply_problem("That thread is no longer in the discussion.", window, cx);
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
                // Posting is done as an account. The words are kept; the
                // existing connection leads back to this reply.
                let provider = self
                    .extensions
                    .read(cx)
                    .forge_opened_address()
                    .map(|(provider, _)| provider);
                self.review.discussion.editor = None;
                window.close_dialog(cx);
                if let Some(provider) = provider {
                    self.review.discussion.after_account = Some(thread);
                    self.open_account_dialog(provider, window, cx);
                }
            }
            Err(ReplyRefusal::Unavailable(why)) => {
                self.set_reply_problem(&why, window, cx);
            }
        }
    }

    fn set_reply_problem(&mut self, problem: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.review.discussion.editor {
            editor.problem = Some(problem.to_owned());
        }
        window.refresh();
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
                crate::drafts::ReplyAttempt {
                    at: crate::coverage::now(),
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
            if let Some(editor) = &mut self.review.discussion.editor {
                editor.problem = Some(
                    "This attempt could not be recorded on this device, so nothing was sent. \
                     Your text is kept."
                        .to_owned(),
                );
            }
            self.extensions
                .update(cx, |host, cx| host.cancel_forge_write(cx));
            cx.notify();
            return;
        }
        self.extensions
            .update(cx, |host, cx| host.confirm_forge_write(cx));
    }

    /// Go back from the confirmation to the text, sending nothing.
    fn back_to_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        if let Some(editor) = &self.review.discussion.editor {
            editor.input.read(cx).focus_handle(cx).focus(window, cx);
        }
        window.refresh();
        cx.notify();
    }

    /// Close the editor. The text stays; nothing is sent.
    fn close_reply_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.discussion.editor = None;
        window.close_dialog(cx);
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        self.touch_discussion(cx);
    }

    /// Take what the host learned about the reply in flight: what GitHub
    /// answered becomes what the thread says.
    pub(super) fn advance_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                // and Escape closes; it is not the editor's text box any more.
                if !self.review.reply_focus.contains_focused(window, cx) {
                    self.review.reply_focus.focus(window, cx);
                }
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
        let show_in_editor = !sent
            && self
                .review
                .discussion
                .editor
                .as_ref()
                .is_some_and(|editor| editor.thread == thread);
        if show_in_editor {
            let words = outcome.words(&self.opened_provider_title(cx));
            if let Some(editor) = &mut self.review.discussion.editor {
                editor.problem = Some(words);
            }
        }
        if sent
            && self
                .review
                .discussion
                .editor
                .as_ref()
                .is_some_and(|editor| editor.thread == thread)
        {
            self.review.discussion.editor = None;
            window.close_dialog(cx);
            self.detail_focus.focus(window, cx);
        }
        self.review.discussion.outcomes.insert(thread, outcome);
        // The host has said all it will; clear it so the next reply is new.
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_write(cx));
        self.touch_discussion(cx);
        if show_in_editor && let Some(editor) = &self.review.discussion.editor {
            editor.input.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// The reply editor and, once the provider has described the reply, the
    /// confirmation that replaces it.
    fn render_reply_editor(&self, this: Entity<Proofread>, dialog: Dialog, cx: &mut App) -> Dialog {
        let Some(editor) = &self.review.discussion.editor else {
            return dialog;
        };
        let owner = editor.input.entity_id();
        let thread = editor.thread.clone();
        let host = self.extensions.read(cx);
        let write = host.forge_write().filter(|write| write.thread() == &thread);
        let set = match host.forge_threads() {
            Some(ForgeThreads::Loaded(set)) => Some(set),
            _ => None,
        };
        let shown = set.as_ref().and_then(|set| set.thread(&thread));
        let (repository, title) = host
            .forge_reviews()
            .and_then(|reviews| {
                reviews.reviews().first().map(|review| {
                    (
                        review.metadata().id().as_str().to_owned(),
                        review.metadata().title().to_owned(),
                    )
                })
            })
            .unwrap_or_default();
        let place = shown
            .map(|found| {
                let placement = self
                    .detail
                    .read(cx)
                    .comparison()
                    .zip(self.shown_scope(cx))
                    .map_or(Placement::Outdated, |(comparison, scope)| {
                        found.placement(comparison, &scope.head_revision)
                    });
                discussion::place_words(found, &placement)
            })
            .unwrap_or_default();
        let started_by = shown
            .map(|found| {
                format!(
                    "started by {}: “{}”",
                    found.root().author(),
                    first_words(found.root().body(), 60)
                )
            })
            .unwrap_or_default();
        let destination = format!("{repository} “{title}” · the thread on {place}, {started_by}");
        let provider = self.opened_provider_title(cx);
        let theme = cx.theme();

        let mut content = div()
            .id("proofread-reply-editor")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0();
        let (dialog_title, footer) = match &write {
            Some(ForgeWrite::Confirm(prepared)) => {
                content = content.child(self.render_reply_confirmation(
                    this.clone(),
                    prepared,
                    &destination,
                    cx,
                ));
                (
                    format!("Post this reply to {provider}?"),
                    gpui_kit::base::h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("proofread-reply-back")
                                .small()
                                .ghost()
                                .label("Back to editing")
                                .accessibility_label(
                                    "Go back to editing the reply; nothing is sent",
                                )
                                .on_click({
                                    let this = this.clone();
                                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                        this.update(cx, |view, cx| view.back_to_reply(window, cx));
                                    }
                                }),
                        )
                        .child(
                            Button::new("proofread-reply-post")
                                .small()
                                .outline()
                                .label(format!("Post reply on {provider}"))
                                .accessibility_label(format!(
                                    "Post this reply on {provider}. Ctrl+Shift+Enter"
                                ))
                                .on_click({
                                    let this = this.clone();
                                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                        this.update(cx, |view, cx| view.post_reply(cx));
                                    }
                                }),
                        ),
                )
            }
            Some(ForgeWrite::Preparing { .. }) | Some(ForgeWrite::Sending { .. }) => {
                let sending = matches!(write, Some(ForgeWrite::Sending { .. }));
                let words = if sending {
                    format!("Posting the reply to {provider}… do not close the window.")
                } else {
                    format!("Preparing the reply with {provider}. Nothing has been sent.")
                };
                content = content.child(
                    div()
                        .id("proofread-reply-working")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(words.clone())
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(words),
                );
                (
                    format!("Reply in this thread on {provider}"),
                    gpui_kit::base::h_flex().justify_end().gap_2().child(
                        Button::new("proofread-reply-cancel")
                            .small()
                            .ghost()
                            .label("Close")
                            .disabled(sending)
                            .on_click({
                                let this = this.clone();
                                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                    this.update(cx, |view, cx| view.close_reply_editor(window, cx));
                                }
                            }),
                    ),
                )
            }
            _ => {
                content = content
                    .children(
                        self.review
                            .discussion
                            .replies
                            .attempt(&thread)
                            .map(|attempt| {
                                let warning = UnconfirmedReply {
                                    attempt: attempt.clone(),
                                    looks_posted: false,
                                }
                                .warning(&provider);
                                div()
                                    .id("proofread-reply-unconfirmed")
                                    .role(Role::Alert)
                                    .test_support()
                                    .aria_label(warning.clone())
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(theme.warning)
                                    .child(warning)
                            }),
                    )
                    .child(
                        div()
                            .id("proofread-reply-destination")
                            .role(Role::Label)
                            .test_support()
                            .aria_label(format!(
                                "Reply in this thread on {provider}: {destination}"
                            ))
                            .text_sm()
                            .font_medium()
                            .child(format!("Replying on {provider}: {destination}")),
                    )
                    .child(
                        div()
                            .id("proofread-reply-note")
                            .role(Role::Label)
                            .test_support()
                            .aria_label(format!(
                                "This reply is posted to {provider} in this thread, where the pull \
                                 request's participants can read it, once you confirm. It is not \
                                 a private finding. Until then it stays on this device."
                            ))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "This reply is posted to {provider} in this thread, where the pull \
                                 request's participants can read it, once you confirm. It is not \
                                 a private finding. Until then it stays on this device."
                            )),
                    )
                    .child(
                        Textarea::new(&editor.input)
                            .accessibility_id("proofread-reply-text")
                            .aria_label("Reply text")
                            .h(rems(9.)),
                    );
                if let Some(problem) = &editor.problem {
                    content = content.child(
                        div()
                            .id("proofread-reply-problem")
                            .role(Role::Alert)
                            .test_support()
                            .aria_label(problem.clone())
                            .text_xs()
                            .text_color(theme.danger)
                            .child(problem.clone()),
                    );
                }
                content = content.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Ctrl+Enter reviews the reply before anything is sent · Esc closes and keeps your text"),
                );
                (
                    format!("Reply in this thread on {provider}"),
                    gpui_kit::base::h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("proofread-reply-cancel")
                                .small()
                                .ghost()
                                .label("Close")
                                .accessibility_label("Close the editor and keep the unsent text")
                                .on_click({
                                    let this = this.clone();
                                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                        this.update(cx, |view, cx| {
                                            view.close_reply_editor(window, cx)
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new("proofread-reply-review")
                                .small()
                                .outline()
                                .label("Review reply…")
                                .accessibility_label(format!(
                                    "Review this reply before posting it on {provider}"
                                ))
                                .on_click({
                                    let this = this.clone();
                                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                        this.update(cx, |view, cx| view.review_reply(window, cx));
                                    }
                                }),
                        ),
                )
            }
        };
        dialog
            .title(dialog_title)
            .child(content)
            .footer(footer)
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    if view
                        .review
                        .discussion
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.input.entity_id() == owner)
                    {
                        view.review.discussion.editor = None;
                        view.extensions
                            .update(cx, |host, cx| host.cancel_forge_write(cx));
                        view.review.discussion.local += 1;
                    }
                    view.complete_deferred_close(cx);
                });
            })
    }

    /// What the reviewer reads before the reply is posted: where it goes, as
    /// which account, the request, and the exact text.
    fn render_reply_confirmation(
        &self,
        view: Entity<Proofread>,
        prepared: &PreparedReply,
        destination: &str,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let line = |id: &'static str, text: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .child(text)
        };
        let account = match prepared.account() {
            Some(login) => format!("Posted as: {login} (the account connected on this device)"),
            None => "Posted as: the account connected on this device".to_owned(),
        };
        div()
            .id("proofread-reply-confirmation")
            .role(Role::Group)
            .test_support()
            .aria_label("Confirm the reply before it is posted")
            .track_focus(&self.review.reply_focus)
            .tab_stop(true)
            .key_context(crate::REPLY_CONFIRM_KEY_CONTEXT)
            .on_action(move |_: &crate::PostReply, _, cx| {
                view.update(cx, |view, cx| view.post_reply(cx));
            })
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Nothing has been sent yet. Posting is public to the pull request's \
                         participants. Ctrl+Shift+Enter posts · Esc closes and keeps your text.",
            ))
            .child(line(
                "proofread-reply-confirm-destination",
                format!(
                    "Posting to {}: {destination}",
                    self.opened_provider_title(cx)
                ),
            ))
            .children(
                self.review
                    .discussion
                    .replies
                    .attempt(prepared.thread())
                    .map(|attempt| {
                        let warning = UnconfirmedReply {
                            attempt: attempt.clone(),
                            looks_posted: false,
                        }
                        .warning(&self.opened_provider_title(cx));
                        div()
                            .id("proofread-reply-confirm-unconfirmed")
                            .role(Role::Alert)
                            .test_support()
                            .aria_label(warning.clone())
                            .min_w_0()
                            .whitespace_normal()
                            .text_sm()
                            .font_medium()
                            .text_color(theme.warning)
                            .child(warning)
                    }),
            )
            .child(line("proofread-reply-confirm-account", account))
            .child(line(
                "proofread-reply-confirm-request",
                format!(
                    "Request: {} {}{} — {}",
                    prepared.method(),
                    prepared.api(),
                    prepared.path(),
                    prepared.destination()
                ),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Exact text of your reply:"),
            )
            .child(
                div()
                    .min_w_0()
                    .max_h(rems(10.))
                    .overflow_y_scrollbar()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .child(
                        div()
                            .id("proofread-reply-confirm-text")
                            .role(Role::Label)
                            .test_support()
                            .aria_label(prepared.text().to_owned())
                            .min_w_0()
                            .whitespace_normal()
                            .px_2()
                            .py_1()
                            .child(prepared.text().to_owned()),
                    ),
            )
            .into_any_element()
    }

    /// The discussion's button in the detail heading, with what it holds.
    pub(super) fn discussion_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.threads_state(cx)?;
        let open = self.review.discussion.panel_open;
        let provider = self.opened_provider_title(cx);
        let (label, name) = match &state {
            ForgeThreads::Loaded(set) => (
                format!("Discussion · {}", set.threads().len()),
                format!(
                    "{provider} discussion, {}",
                    discussion::count_phrase(set.threads().len(), &provider)
                ),
            ),
            ForgeThreads::Loading => (
                "Discussion…".to_owned(),
                format!("{provider} discussion, loading"),
            ),
            ForgeThreads::Unsupported => (
                "Discussion · not supported".to_owned(),
                format!(
                    "Discussion, not supported by {}",
                    self.opened_provider_title(cx)
                ),
            ),
            ForgeThreads::Failed(_) => (
                "Discussion · !".to_owned(),
                format!("{provider} discussion, could not be loaded"),
            ),
        };
        Some(
            Button::new("proofread-discussion-toggle")
                .xsmall()
                .ghost()
                .flex_shrink_0()
                .label(label)
                .selected(open)
                .aria_expanded(open)
                .accessibility_label(name)
                .tooltip(format!(
                    "The pull request's discussion on {provider}. Ctrl+Alt+T"
                ))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_discussion(window, cx);
                }))
                .into_any_element(),
        )
    }

    /// Say, where the diff is, what the discussion's state is when it is not
    /// simply loaded: still loading, unreadable, not offered, or cut off.
    pub(super) fn render_discussion_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.threads_state(cx)?;
        let provider_title = self.opened_provider_title(cx);
        let theme = cx.theme();
        let (id, text, alert, retry, connect): (&'static str, String, bool, bool, bool) =
            match &state {
                ForgeThreads::Loading => (
                    "proofread-discussion-loading",
                    format!("Loading the {provider_title} discussion…"),
                    false,
                    false,
                    false,
                ),
                ForgeThreads::Unsupported => (
                    "proofread-discussion-unsupported",
                    format!(
                        "{} does not support reading a pull request's discussion, so no \
                         threads are shown. The diff is unaffected.",
                        self.opened_provider_title(cx)
                    ),
                    false,
                    false,
                    false,
                ),
                ForgeThreads::Failed(failure) => {
                    let account = matches!(
                        failure.kind(),
                        ForgeFailureKind::AccountRequired | ForgeFailureKind::AccountRejected
                    );
                    (
                        "proofread-discussion-failed",
                        format!(
                            "The {provider_title} discussion could not be loaded: {} The diff is \
                             unaffected.",
                            failure.message()
                        ),
                        true,
                        true,
                        account,
                    )
                }
                ForgeThreads::Loaded(set) if set.truncated().any() => {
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
                    (
                        "proofread-discussion-truncated",
                        format!(
                            "Only part of the {provider_title} discussion is shown: the {} were cut \
                             off at Proofread's limit. The rest is on {provider_title}.",
                            parts.join(", ")
                        ),
                        true,
                        false,
                        false,
                    )
                }
                ForgeThreads::Loaded(_) => return self.render_discussion_hint(cx),
            };
        let provider = self
            .extensions
            .read(cx)
            .forge_opened_address()
            .map(|(provider, _)| provider);
        let mut row = div()
            .id(id)
            .role(if alert { Role::Alert } else { Role::Status })
            .test_support()
            .aria_label(text.clone())
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(if alert {
                theme.danger
            } else {
                theme.muted_foreground
            })
            .child(div().min_w_0().whitespace_normal().child(text));
        if retry {
            row = row.child(
                Button::new("proofread-discussion-retry")
                    .xsmall()
                    .outline()
                    .label("Retry")
                    .accessibility_label(format!("Load the {provider_title} discussion again"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.refresh_discussion(cx);
                    })),
            );
        }
        if connect && let Some(provider) = provider {
            row = row.child(
                Button::new("proofread-discussion-connect")
                    .xsmall()
                    .outline()
                    .label("Connect account…")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.open_account_dialog(provider.clone(), window, cx);
                    })),
            );
        }
        Some(row.into_any_element())
    }

    /// What the thread commands last said, once the discussion is loaded.
    fn render_discussion_hint(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.review.discussion.notice.clone()?;
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-discussion-notice")
                .role(Role::Status)
                .test_support()
                .aria_label(notice.clone())
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(notice)
                .into_any_element(),
        )
    }

    /// The discussion: the pull request's conversation and review summaries as
    /// context, every thread that is not on this comparison, and every thread
    /// with a way to it.
    fn render_discussion_dialog(
        &self,
        this: Entity<Proofread>,
        dialog: Dialog,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let Some(panel) = self.render_discussion_panel(cx) else {
            return dialog;
        };
        dialog
            .title(format!("{} discussion", self.opened_provider_title(cx)))
            .child(panel)
            .footer(
                gpui_kit::base::h_flex().justify_end().child(
                    Button::new("proofread-discussion-close")
                        .small()
                        .ghost()
                        .label("Close")
                        .accessibility_label(format!(
                            "Close the {} discussion",
                            self.opened_provider_title(cx)
                        ))
                        .on_click({
                            let this = this.clone();
                            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                window.close_dialog(cx);
                                this.update(cx, |view, cx| {
                                    view.review.discussion.panel_open = false;
                                    view.detail_focus.focus(window, cx);
                                    cx.notify();
                                });
                            }
                        }),
                ),
            )
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    view.review.discussion.panel_open = false;
                    cx.notify();
                });
            })
    }

    fn render_discussion_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.review.discussion.panel_open {
            return None;
        }
        self.discussion_panel_content(cx)
    }

    /// The discussion's conversation, outdated threads and every thread. The
    /// discussion dialog and the Threads tab of the list column show this same
    /// list.
    pub(super) fn discussion_panel_content(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.threads_state(cx)?;
        let provider = self.opened_provider_title(cx);
        let theme = cx.theme();
        let mut rows = div()
            .flex()
            .flex_col()
            .max_h(rems(26.))
            .overflow_y_scrollbar();
        let status = |id: &'static str, text: &str| {
            div()
                .id(id)
                .role(Role::Status)
                .test_support()
                .aria_label(text.to_owned())
                .px_3()
                .py_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text.to_owned())
        };
        let mut heading = format!("{provider} discussion");
        match &state {
            ForgeThreads::Loading => {
                rows = rows.child(status(
                    "proofread-discussion-panel-loading",
                    &format!("Loading the {provider} discussion…"),
                ));
            }
            ForgeThreads::Unsupported => {
                rows = rows.child(status(
                    "proofread-discussion-panel-unsupported",
                    &format!(
                        "{} does not support reading a pull request's discussion.",
                        self.opened_provider_title(cx)
                    ),
                ));
            }
            ForgeThreads::Failed(failure) => {
                rows = rows.child(status(
                    "proofread-discussion-panel-failed",
                    &format!("The discussion could not be loaded: {}", failure.message()),
                ));
            }
            ForgeThreads::Loaded(set) => {
                heading = format!(
                    "{provider} discussion · {} · {} conversation items",
                    discussion::count_phrase(set.threads().len(), &provider),
                    set.conversation().len()
                );
                if set.is_empty() {
                    rows = rows.child(status(
                        "proofread-discussion-empty",
                        "No one has commented on this pull request yet.",
                    ));
                }
                let shown = self.shown_threads(cx).unwrap_or_default();
                let on_reply: ThreadHandler = {
                    let view = cx.entity();
                    std::rc::Rc::new(move |id, window, cx| {
                        let id = id.clone();
                        view.update(cx, |this, cx| this.reply_to_thread(Some(id), window, cx));
                    })
                };
                let on_select: ThreadHandler = {
                    let view = cx.entity();
                    std::rc::Rc::new(move |id, _, cx| {
                        let id = id.clone();
                        view.update(cx, |this, cx| this.select_thread(&id, cx));
                    })
                };
                let on_settle: SettleHandler = {
                    let view = cx.entity();
                    std::rc::Rc::new(move |id, how, _, cx| {
                        let id = id.clone();
                        view.update(cx, |this, cx| this.settle_reply(&id, how, cx));
                    })
                };
                if !set.conversation().is_empty() {
                    rows = rows.child(
                        div()
                            .id("proofread-conversation-heading")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label("Conversation and review summaries, read-only")
                            .px_3()
                            .pt_1()
                            .text_xs()
                            .font_medium()
                            .child("Conversation and review summaries · read-only, plain text"),
                    );
                    for (index, item) in set.conversation().iter().enumerate() {
                        let _ = matches!(item.kind(), ConversationKind::Comment);
                        rows = rows.child(discussion::conversation_row(item, index, cx));
                    }
                }
                let outdated: Vec<&ShownThread> = shown
                    .iter()
                    .filter(|shown| matches!(shown.placement, Placement::Outdated))
                    .collect();
                if !outdated.is_empty() {
                    rows = rows.child(
                        div()
                            .id("proofread-outdated-heading")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label("Outdated threads: not on this comparison")
                            .px_3()
                            .pt_1()
                            .text_xs()
                            .font_medium()
                            .child("Outdated threads · not on the comparison on screen"),
                    );
                    for shown in outdated {
                        rows = rows.child(discussion::card(
                            "outdated-thread",
                            shown,
                            on_reply.clone(),
                            on_select.clone(),
                            on_settle.clone(),
                            cx,
                        ));
                    }
                }
                if !shown.is_empty() {
                    rows = rows.child(
                        div()
                            .id("proofread-thread-list-heading")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label(format!("Every {provider} thread, in reading order"))
                            .px_3()
                            .pt_1()
                            .text_xs()
                            .font_medium()
                            .child("Every thread · Ctrl+Alt+N and Ctrl+Alt+P step through them"),
                    );
                    for shown in &shown {
                        rows = rows.child(self.thread_row(shown, cx));
                    }
                }
            }
        }
        Some(
            div()
                .id("proofread-discussion-panel")
                .role(Role::Group)
                .test_support()
                .aria_label(format!("{provider} discussion"))
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("proofread-discussion-heading")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(format!(
                            "{heading} · shared on {provider}, plain text as written"
                        ))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().min_w_0().flex_1().truncate().child(format!(
                            "{heading} · shared on {provider}, plain text as written"
                        )))
                        .child(
                            Button::new("proofread-discussion-refresh")
                                .xsmall()
                                .ghost()
                                .label("Refresh")
                                .accessibility_label(format!(
                                    "Read the {provider} discussion again"
                                ))
                                .tooltip("Ctrl+Alt+Shift+T")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.refresh_discussion(cx);
                                })),
                        ),
                )
                .child(rows)
                .into_any_element(),
        )
    }

    /// One thread as a line of the discussion's list, with a way to it.
    fn thread_row(&self, shown: &ShownThread, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let id = shown.thread.id().clone();
        let on_page = shown.shown_path().is_some();
        let root = shown.thread.root();
        let said = format!(
            "{} on {} · {}: {}",
            discussion::thread_note(&shown.provider),
            shown.place(),
            root.author(),
            first_words(root.body(), 60)
        );
        let go = {
            let id = id.clone();
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.show_thread(&id, window, cx);
            })
        };
        div()
            .id(ElementId::Name(
                format!("proofread-thread-row/{}", id.as_str()).into(),
            ))
            .role(Role::ListItem)
            .test_support()
            .aria_label(said.clone())
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(format!("{}{said}", if shown.selected { "▶ " } else { "" })),
            )
            .when(on_page, |this| {
                this.child(
                    Button::new(ElementId::Name(
                        format!("proofread-thread-go/{}", id.as_str()).into(),
                    ))
                    .xsmall()
                    .ghost()
                    .label("Show")
                    .accessibility_label(format!("Show where this {} thread is", shown.provider))
                    .on_click(go),
                )
            })
            .into_any_element()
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
            .update(cx, |detail, cx| detail.reveal_thread(&placement, cx))
        {
            self.detail_focus.focus(window, cx);
        }
        self.sync_discussion(cx);
    }
}

impl DiscussionState {
    pub(super) fn store(&self) -> Option<crate::drafts::DraftStore> {
        self.replies.store()
    }

    pub(super) fn with_store(store: Option<crate::drafts::DraftStore>) -> Self {
        Self {
            replies: Replies::with_store(store),
            ..Self::default()
        }
    }

    fn replies_scope(&self) -> Option<&ReviewScope> {
        self.replies.scope()
    }
}
