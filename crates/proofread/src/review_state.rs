//! One word for where a review stands, about what happens next.
//!
//! The way around the application never counts marked files: marking is a help,
//! not a step a review has to finish. What a list of reviews says instead is
//! whether the review asks something of the reviewer (it changed since they
//! looked, or someone asked for it) or only where it stands (they are writing
//! findings, they sent their review, they opened it and wrote nothing).
//!
//! The state is derived, never stored: [`state_of`] reads the facts the
//! application already keeps, so it cannot drift from them.

/// Where a review stands. The first that applies is the one shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReviewState {
    /// A newer revision than the one the review was read at exists.
    Updated,
    /// Someone asked for the reviewer's review, and they have not opened it.
    Requested,
    /// The reviewer has findings that are not sent.
    Drafting,
    /// The reviewer sent their review and wrote nothing since.
    Sent,
    /// The reviewer opened it and wrote nothing.
    Seen,
}

impl ReviewState {
    /// The state as a list says it.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Updated => "Updated",
            Self::Requested => "Requested",
            Self::Drafting => "Drafting",
            Self::Sent => "Sent",
            Self::Seen => "Seen",
        }
    }

    /// Whether the review asks something of the reviewer, rather than only
    /// saying where it stands. These are drawn louder and counted in the title
    /// bar.
    pub(crate) fn asks_for_you(self) -> bool {
        matches!(self, Self::Updated | Self::Requested)
    }
}

/// What is known about one review, from the records the application keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The review has been on screen on this device.
    pub(crate) opened: bool,
    /// Its branch or pull request has moved past the revision it was read at.
    pub(crate) newer: bool,
    /// It is a pull request that asks for the reviewer's review.
    pub(crate) requested: bool,
    /// How many of its findings have not been sent.
    pub(crate) unsent: usize,
    /// Something of it was sent to its forge.
    pub(crate) sent: bool,
}

/// The state a list shows for a review, or none for one nobody has opened or
/// asked for (a branch that is only listed).
pub(crate) fn state_of(facts: Facts) -> Option<ReviewState> {
    if !facts.opened {
        return facts.requested.then_some(ReviewState::Requested);
    }
    Some(if facts.newer {
        ReviewState::Updated
    } else if facts.unsent > 0 {
        ReviewState::Drafting
    } else if facts.sent {
        ReviewState::Sent
    } else {
        ReviewState::Seen
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> Facts {
        Facts {
            opened: true,
            ..Facts::default()
        }
    }

    #[test]
    fn a_branch_nobody_opened_or_asked_for_has_no_state() {
        assert_eq!(state_of(Facts::default()), None);
    }

    #[test]
    fn a_requested_pull_request_asks_for_you_until_it_is_opened() {
        let requested = Facts {
            requested: true,
            ..Facts::default()
        };
        assert_eq!(state_of(requested), Some(ReviewState::Requested));
        assert!(ReviewState::Requested.asks_for_you());
        assert_eq!(
            state_of(Facts {
                opened: true,
                ..requested
            }),
            Some(ReviewState::Seen),
            "once opened it says where it stands, not that it was asked for"
        );
    }

    #[test]
    fn a_newer_revision_comes_before_everything_the_reviewer_did() {
        let state = state_of(Facts {
            newer: true,
            unsent: 2,
            sent: true,
            ..opened()
        });
        assert_eq!(state, Some(ReviewState::Updated));
        assert!(ReviewState::Updated.asks_for_you());
    }

    #[test]
    fn a_newer_revision_of_a_review_never_opened_is_not_news() {
        let state = state_of(Facts {
            newer: true,
            ..Facts::default()
        });
        assert_eq!(state, None);
    }

    #[test]
    fn unsent_findings_are_drafting_even_after_a_review_was_sent() {
        let state = state_of(Facts {
            unsent: 1,
            sent: true,
            ..opened()
        });
        assert_eq!(state, Some(ReviewState::Drafting));
        assert!(!ReviewState::Drafting.asks_for_you());
    }

    #[test]
    fn a_sent_review_with_nothing_new_is_sent_and_an_empty_one_is_seen() {
        assert_eq!(
            state_of(Facts {
                sent: true,
                ..opened()
            }),
            Some(ReviewState::Sent)
        );
        assert_eq!(state_of(opened()), Some(ReviewState::Seen));
        assert!(!ReviewState::Sent.asks_for_you());
        assert!(!ReviewState::Seen.asks_for_you());
    }
}
