use std::collections::BTreeMap;

use proofread_review_discussion::ThreadId;
use proofread_review_store::{DraftStore, ReplyAttempt, SavedReplies};

use crate::scope::ReviewScope;

#[derive(Default)]
pub(crate) struct Replies {
    store: Option<DraftStore>,
    scope: Option<ReviewScope>,
    texts: BTreeMap<String, String>,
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

    pub(crate) fn scope(&self) -> Option<&ReviewScope> {
        self.scope.as_ref()
    }

    pub(crate) fn get(&self, thread: &ThreadId) -> Option<&str> {
        self.texts.get(thread.as_str()).map(String::as_str)
    }

    pub(crate) fn set(&mut self, thread: &ThreadId, text: &str) -> bool {
        if text.trim().is_empty() {
            self.texts.remove(thread.as_str());
        } else {
            self.texts
                .insert(thread.as_str().to_owned(), text.to_owned());
        }
        self.keep()
    }

    pub(crate) fn clear(&mut self, thread: &ThreadId) -> bool {
        self.texts.remove(thread.as_str());
        self.attempts.remove(thread.as_str());
        self.keep()
    }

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

    pub(crate) fn forget_attempt(&mut self, thread: &ThreadId) -> bool {
        self.attempts.remove(thread.as_str()).is_none() || self.keep()
    }

    pub(crate) fn settle_on_forge(&mut self, thread: &ThreadId) -> bool {
        self.clear(thread)
    }

    pub(crate) fn settle_not_on_forge(&mut self, thread: &ThreadId) -> bool {
        if let Some(attempt) = self.attempts.remove(thread.as_str()) {
            self.texts
                .entry(thread.as_str().to_owned())
                .or_insert(attempt.text);
        }
        self.keep()
    }

    pub(crate) fn discard(&mut self, thread: &ThreadId) -> bool {
        self.clear(thread)
    }

    /// Whether all of it is on this device.
    pub(crate) fn keep(&self) -> bool {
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
