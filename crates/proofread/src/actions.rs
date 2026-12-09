//! Plugin-provided finding actions in the workspace: what an invocation was
//! made on, whether its answer is still wanted, and the words that tell the
//! reviewer what happened.
//!
//! An action is invoked by the reviewer on one finding and answers with one
//! inert effect that the workspace applies itself. Whatever it answers is
//! applied only if the finding and the review are as they were when the reviewer
//! pressed the button; otherwise the answer is dropped and the reviewer is told
//! so. The words live here so the card, the draft and the notice say the same
//! thing.

use proofread_review::{ComparisonId, FindingId};

use crate::findings::ReviewScope;
// Temporary re-export: an action's name as the reviewer reads it moved to
// `proofread-ui-findings` with the card's menu; callers still name
// `crate::actions::provided` until the re-exports are contracted.
pub(crate) use proofread_ui_findings::words::provided;

/// What an invocation was made on, as it was when the reviewer pressed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pending {
    /// The workspace's number for this invocation.
    pub(crate) invocation: u64,
    /// The finding the action was asked about, and its words at that moment.
    pub(crate) finding: FindingId,
    pub(crate) text: String,
    /// The review and the comparison the finding was shown in.
    pub(crate) scope: ReviewScope,
    pub(crate) comparison: Option<ComparisonId>,
    /// The action's key, its title and the name of its plugin.
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) provider: String,
}

/// What the workspace remembers about finding actions.
#[derive(Default)]
pub(crate) struct ActionUi {
    pub(crate) pending: Option<Pending>,
    /// The number the next invocation takes.
    pub(crate) next: u64,
}

/// What the workspace shows now, for the answer's last check.
pub(crate) struct Now<'a> {
    pub(crate) scope: Option<&'a ReviewScope>,
    pub(crate) comparison: Option<&'a ComparisonId>,
    /// The words of the finding, or `None` when it is gone.
    pub(crate) finding_text: Option<&'a str>,
}

/// Whether the answer to `pending` may still be applied, or why it may not.
pub(crate) fn still_wanted(pending: &Pending, now: &Now<'_>) -> Result<(), &'static str> {
    let Some(scope) = now.scope else {
        return Err("no review is open any more");
    };
    if !scope.same_review(&pending.scope) {
        return Err("another review was opened");
    }
    if scope != &pending.scope || now.comparison != pending.comparison.as_ref() {
        return Err("the review moved to a newer comparison");
    }
    match now.finding_text {
        None => Err("the finding was removed"),
        Some(text) if text != pending.text => Err("the finding's words changed"),
        Some(_) => Ok(()),
    }
}

pub(crate) fn dropped(pending: &Pending, why: &str) -> String {
    format!(
        "{} (plugin {}): its answer was dropped because {why}. Nothing was changed.",
        pending.title, pending.provider
    )
}

pub(crate) fn failed(pending: &Pending, message: &str) -> String {
    format!(
        "{} (plugin {}) did not work: {message}. Nothing was changed.",
        pending.title, pending.provider
    )
}

pub(crate) fn unloaded(pending: &Pending) -> String {
    format!(
        "{} (plugin {}): its plugin was disabled or unloaded before it answered. Nothing was \
         changed.",
        pending.title, pending.provider
    )
}

pub(crate) fn copied(pending: &Pending) -> String {
    format!(
        "Copied the text from {} (plugin {}) to the clipboard. The finding was not changed.",
        pending.title, pending.provider
    )
}

/// What the composer says above a suggestion, so it is never mistaken for words
/// the reviewer wrote.
pub(crate) fn suggestion_banner(pending: &Pending) -> String {
    format!(
        "Suggested by {} (plugin {}). Nothing changes until you save (Ctrl+Enter); Discard keeps \
         the finding as it is.",
        pending.title, pending.provider
    )
}

#[cfg(test)]
mod tests {
    use proofread_review::{ReviewId, ReviewKey, ReviewSourceId};

    use super::*;

    fn scope(head: &str) -> ReviewScope {
        ReviewScope {
            key: ReviewKey::new(ReviewSourceId::new("s"), ReviewId::new("r")),
            base_revision: "b".to_owned(),
            head_revision: head.to_owned(),
        }
    }

    fn pending() -> Pending {
        Pending {
            invocation: 1,
            finding: FindingId::new("f1"),
            text: "words".to_owned(),
            scope: scope("h1"),
            comparison: Some(ComparisonId::new("c1")),
            key: "plug/nit".to_owned(),
            title: "Mark as nit".to_owned(),
            provider: "Example review tools".to_owned(),
        }
    }

    #[test]
    fn an_answer_is_wanted_only_while_everything_is_as_it_was() {
        let pending = pending();
        let same_scope = scope("h1");
        let comparison = ComparisonId::new("c1");
        let wanted = Now {
            scope: Some(&same_scope),
            comparison: Some(&comparison),
            finding_text: Some("words"),
        };
        assert_eq!(still_wanted(&pending, &wanted), Ok(()));
        assert_eq!(
            still_wanted(
                &pending,
                &Now {
                    scope: None,
                    ..wanted
                }
            ),
            Err("no review is open any more")
        );
        let other_review = ReviewScope {
            key: ReviewKey::new(ReviewSourceId::new("s"), ReviewId::new("other")),
            ..scope("h1")
        };
        assert_eq!(
            still_wanted(
                &pending,
                &Now {
                    scope: Some(&other_review),
                    ..wanted
                }
            ),
            Err("another review was opened")
        );
        let newer = scope("h2");
        assert_eq!(
            still_wanted(
                &pending,
                &Now {
                    scope: Some(&newer),
                    ..wanted
                }
            ),
            Err("the review moved to a newer comparison")
        );
        let other_comparison = ComparisonId::new("c2");
        assert_eq!(
            still_wanted(
                &pending,
                &Now {
                    comparison: Some(&other_comparison),
                    ..wanted
                }
            ),
            Err("the review moved to a newer comparison")
        );
        assert_eq!(
            still_wanted(
                &pending,
                &Now {
                    finding_text: None,
                    ..wanted
                }
            ),
            Err("the finding was removed")
        );
        assert_eq!(
            still_wanted(
                &pending,
                &Now {
                    finding_text: Some("other words"),
                    ..wanted
                }
            ),
            Err("the finding's words changed")
        );
    }

    #[test]
    fn the_words_name_the_action_and_its_plugin_and_say_nothing_changed() {
        let pending = pending();
        assert_eq!(
            provided("Mark as nit", "Example review tools"),
            "Mark as nit · from Example review tools (plugin)"
        );
        for words in [
            dropped(&pending, "the finding was removed"),
            failed(&pending, "it broke"),
            unloaded(&pending),
        ] {
            assert!(
                words.contains("Mark as nit (plugin Example review tools)"),
                "{words}"
            );
            assert!(words.ends_with("Nothing was changed."), "{words}");
        }
        assert!(copied(&pending).contains("The finding was not changed."));
        assert!(suggestion_banner(&pending).contains("Nothing changes until you save"));
    }
}
