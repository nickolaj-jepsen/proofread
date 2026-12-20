use proofread_review::{ComparisonId, FindingId};

use crate::scope::ReviewScope;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pending {
    pub(crate) invocation: u64,
    pub(crate) finding: FindingId,
    pub(crate) text: String,
    pub(crate) scope: ReviewScope,
    pub(crate) comparison: Option<ComparisonId>,
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) provider: String,
}

#[derive(Default)]
pub(crate) struct ActionUi {
    pub(crate) pending: Option<Pending>,
    pub(crate) next: u64,
}

pub(crate) struct Now<'a> {
    pub(crate) scope: Option<&'a ReviewScope>,
    pub(crate) comparison: Option<&'a ComparisonId>,
    pub(crate) finding_text: Option<&'a str>,
}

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
        "{} (plugin {}): its plugin was turned off before it answered. Nothing was changed.",
        pending.title, pending.provider
    )
}

pub(crate) fn copied(pending: &Pending) -> String {
    format!(
        "Copied the text from {} (plugin {}) to the clipboard. The finding was not changed.",
        pending.title, pending.provider
    )
}

pub(crate) fn suggestion_banner(pending: &Pending) -> String {
    let save = proofread_keys::with_primary_key!("", "Enter", "⏎", "");
    format!(
        "Suggested by {} (plugin {}). Nothing changes until you save ({save}); Discard keeps the \
         finding as it is.",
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
