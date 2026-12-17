#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReviewState {
    Updated,
    Requested,
    Drafting,
    Sent,
    Seen,
}

impl ReviewState {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Updated => "Updated",
            Self::Requested => "Requested",
            Self::Drafting => "Drafting",
            Self::Sent => "Sent",
            Self::Seen => "Seen",
        }
    }

    pub(crate) fn asks_for_you(self) -> bool {
        matches!(self, Self::Updated | Self::Requested)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) opened: bool,
    pub(crate) newer: bool,
    pub(crate) requested: bool,
    pub(crate) unsent: usize,
    pub(crate) sent: bool,
}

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
