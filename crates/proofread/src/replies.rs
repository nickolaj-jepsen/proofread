//! The reviewer's unsent replies to forge threads, kept beside the review's
//! draft: which review they belong to, the text of each, and the sends that
//! were started and never confirmed.
//!
//! This is composition: it opens the review store for the review on screen.
//! The thread card and its words in [`proofread_ui_discussion::discussion`] read only what this
//! hands them.

use std::collections::BTreeMap;

use proofread_review_discussion::ThreadId;
use proofread_review_store::{DraftStore, ReplyAttempt, SavedReplies};

use crate::scope::ReviewScope;

/// The reviewer's unsent replies of the review on screen.
///
/// They are private text: kept on this device beside the review's draft,
/// published by nothing but the confirmed reply, and never part of the findings.
#[derive(Default)]
pub(crate) struct Replies {
    store: Option<DraftStore>,
    scope: Option<ReviewScope>,
    texts: BTreeMap<String, String>,
    /// The threads where a send was started and never confirmed.
    attempts: BTreeMap<String, ReplyAttempt>,
}

impl Replies {
    pub(crate) fn store(&self) -> Option<DraftStore> {
        self.store.clone()
    }

    pub(crate) fn with_store(store: Option<DraftStore>) -> Self {
        Self {
            store,
            ..Self::default()
        }
    }

    /// Open the replies of the review `scope` names, or none when no review is
    /// shown. Returns whether the open replies changed.
    pub(crate) fn follow(&mut self, scope: Option<ReviewScope>) -> bool {
        let same = match (&self.scope, &scope) {
            (Some(open), Some(wanted)) => open.key == wanted.key,
            (None, None) => true,
            _ => false,
        };
        if same {
            self.scope = scope;
            return false;
        }
        let saved = match (&self.store, &scope) {
            (Some(store), Some(scope)) => store.load_replies(&scope.key),
            _ => SavedReplies::default(),
        };
        self.texts = saved.texts;
        self.attempts = saved.attempts;
        self.scope = scope;
        true
    }

    /// The review the open replies belong to.
    pub(crate) fn scope(&self) -> Option<&ReviewScope> {
        self.scope.as_ref()
    }

    /// The unsent reply to a thread, when there is one.
    pub(crate) fn get(&self, thread: &ThreadId) -> Option<&str> {
        self.texts.get(thread.as_str()).map(String::as_str)
    }

    /// Keep `text` as the unsent reply to a thread, or forget it when blank.
    /// Returns whether it reached this device.
    pub(crate) fn set(&mut self, thread: &ThreadId, text: &str) -> bool {
        if text.trim().is_empty() {
            self.texts.remove(thread.as_str());
        } else {
            self.texts
                .insert(thread.as_str().to_owned(), text.to_owned());
        }
        self.keep()
    }

    /// Forget the reply to a thread, as the reply it held was posted: the text
    /// and any attempt that was never confirmed.
    pub(crate) fn clear(&mut self, thread: &ThreadId) -> bool {
        self.texts.remove(thread.as_str());
        self.attempts.remove(thread.as_str());
        self.keep()
    }

    /// The attempt to send a reply in this thread that was never confirmed.
    pub(crate) fn attempt(&self, thread: &ThreadId) -> Option<&ReplyAttempt> {
        self.attempts.get(thread.as_str())
    }

    /// Record, before the request leaves, that a send of `attempt` was started.
    /// Returns whether it reached this device: a send that cannot be recorded
    /// must not be made.
    pub(crate) fn begin_attempt(&mut self, thread: &ThreadId, attempt: ReplyAttempt) -> bool {
        let before = self.attempts.insert(thread.as_str().to_owned(), attempt);
        if self.keep() {
            return true;
        }
        match before {
            Some(before) => self.attempts.insert(thread.as_str().to_owned(), before),
            None => self.attempts.remove(thread.as_str()),
        };
        false
    }

    /// The forge refused it, so the attempt never was one: the text stays an
    /// ordinary unsent reply.
    pub(crate) fn forget_attempt(&mut self, thread: &ThreadId) -> bool {
        self.attempts.remove(thread.as_str()).is_none() || self.keep()
    }

    /// The reviewer checked and the reply is on the forge: the private text is
    /// released, and nothing is sent.
    pub(crate) fn settle_on_forge(&mut self, thread: &ThreadId) -> bool {
        self.clear(thread)
    }

    /// The reviewer checked and the reply is not on the forge: it is an
    /// ordinary unsent reply again, in the words that were sent unless the
    /// reviewer has since written others.
    pub(crate) fn settle_not_on_forge(&mut self, thread: &ThreadId) -> bool {
        if let Some(attempt) = self.attempts.remove(thread.as_str()) {
            self.texts
                .entry(thread.as_str().to_owned())
                .or_insert(attempt.text);
        }
        self.keep()
    }

    /// Throw the reply away: the text and any attempt.
    pub(crate) fn discard(&mut self, thread: &ThreadId) -> bool {
        self.clear(thread)
    }

    fn keep(&self) -> bool {
        match (&self.store, &self.scope) {
            (Some(store), Some(scope)) => store
                .save_replies(
                    &scope.key,
                    &SavedReplies {
                        texts: self.texts.clone(),
                        attempts: self.attempts.clone(),
                    },
                )
                .is_ok(),
            _ => true,
        }
    }
}
