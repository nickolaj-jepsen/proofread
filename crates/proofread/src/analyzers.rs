//! Background analyzers in the workspace: what a run was started on, whether
//! its result is still wanted, and how a run's outcome is told to the reviewer.
//!
//! A run is started by the reviewer for the comparison on screen and proceeds
//! in the background. Whatever it answers is written only if the review is
//! still at that comparison; otherwise the result is discarded and the reviewer
//! is told so. The words here are the ones the status line, the draft and the
//! run record use, so they stay in one place and say the same thing everywhere.

use crate::words::plural;
use proofread_review::ComparisonId;

use crate::coverage::MarkTally;
use crate::findings::Contributed;
use crate::scope::ReviewScope;

/// What a run was started on, as it was when the reviewer pressed Run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Started {
    /// Which opening of the review this run was started for. The same review
    /// opened again is another visit, even at the same pins.
    pub(crate) visit: u64,
    /// The review, and the revisions it was pinned to.
    pub(crate) scope: ReviewScope,
    /// The comparison the review showed.
    pub(crate) comparison: ComparisonId,
}

/// Whether a result for `started` may still be written, given what the
/// workspace shows now, or why it may not.
///
/// A result belongs to one comparison of one review. After an update to newer
/// revisions, a switch between the merge base and tip to tip, or another review
/// being opened, the comparison on screen is not the one the run was started
/// on, and nothing the run produced is written.
pub(crate) fn still_wanted(
    started: &Started,
    visit: u64,
    scope: Option<&ReviewScope>,
    comparison: Option<&ComparisonId>,
) -> Result<(), &'static str> {
    let Some(scope) = scope else {
        return Err("no review is open any more");
    };
    if !scope.same_review(&started.scope) {
        return Err("another review was opened");
    }
    if visit != started.visit {
        return Err("the review was opened again before its result arrived");
    }
    if scope != &started.scope || comparison != Some(&started.comparison) {
        return Err("the review moved to a newer comparison");
    }
    Ok(())
}

/// What was applied of a result, with what was refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    pub(crate) findings: Contributed,
    pub(crate) marks: MarkTally,
    /// Items the host refused for breaking the contract, and the first reasons.
    pub(crate) refused_total: usize,
    pub(crate) refused: Vec<String>,
}

/// The status of a run that is under way.
pub(crate) fn running(title: &str) -> String {
    format!("{title}: running in the background. You can keep reading and writing.")
}

/// The status of a run whose result was written.
pub(crate) fn applied(title: &str, applied: &Applied) -> String {
    let findings = &applied.findings;
    let marks = &applied.marks;
    let mut done = Vec::new();
    if findings.added > 0 {
        done.push(format!(
            "added {}",
            plural(findings.added, "finding", "findings")
        ));
    }
    if findings.updated > 0 {
        done.push(format!(
            "updated {}",
            plural(findings.updated, "finding", "findings")
        ));
    }
    if findings.withdrawn > 0 {
        done.push(format!(
            "withdrew {}",
            plural(findings.withdrawn, "finding", "findings")
        ));
    }
    if marks.recorded > 0 {
        done.push(format!(
            "marked {} reviewed",
            plural(marks.recorded, "file", "files")
        ));
    }
    let mut text = format!(
        "{title}: {}",
        if done.is_empty() {
            "nothing to add".to_owned()
        } else {
            done.join(", ")
        }
    );
    let mut extras = Vec::new();
    if findings.kept > 0 {
        extras.push(format!(
            "{} it contributed earlier {} left as {}",
            findings.kept,
            if findings.kept == 1 { "was" } else { "were" },
            if findings.kept == 1 {
                "it is"
            } else {
                "they are"
            },
        ));
    }
    if findings.left > 0 {
        extras.push(format!(
            "{} left as you have {} (changed, removed or sent)",
            findings.left,
            if findings.left == 1 { "it" } else { "them" },
        ));
    }
    if marks.held > 0 {
        extras.push(format!(
            "{} left unreviewed",
            plural(
                marks.held,
                "file you unreviewed was",
                "files you unreviewed were"
            )
        ));
    }
    if marks.off > 0 {
        extras.push(format!(
            "{} not recorded because coverage is off",
            plural(marks.off, "coverage mark was", "coverage marks were")
        ));
    }
    if marks.present > 0 {
        extras.push(format!(
            "{} already covered",
            plural(marks.present, "file was", "files were")
        ));
    }
    if marks.not_saved > 0 {
        extras.push(format!(
            "{} could not be saved on this device",
            plural(marks.not_saved, "mark", "marks")
        ));
    }
    if marks.full > 0 {
        extras.push(format!(
            "{} not recorded: the review holds as many as it can",
            plural(marks.full, "mark was", "marks were")
        ));
    }
    if findings.full > 0 {
        extras.push(format!(
            "{} not added: the draft holds as many as it can",
            plural(findings.full, "finding was", "findings were")
        ));
    }
    if findings.refused > 0 {
        extras.push(format!(
            "{} refused by the draft",
            plural(findings.refused, "finding was", "findings were")
        ));
    }
    if applied.refused_total > 0 {
        let listed = applied.refused.len();
        let reasons = applied.refused.join("; ");
        let lead = if applied.refused_total > listed {
            format!("the first {listed} are listed: ")
        } else {
            String::new()
        };
        extras.push(format!(
            "{} refused for breaking the analyzer contract ({lead}{reasons})",
            plural(applied.refused_total, "item was", "items were")
        ));
    }
    for extra in extras {
        text.push_str(" · ");
        text.push_str(&extra);
    }
    text
}

/// The status of a run that failed.
pub(crate) fn failed(title: &str, why: &str) -> String {
    format!("{title}: failed: {why}. Your draft and the other plugins are untouched.")
}

/// The status of a run whose result was not written.
pub(crate) fn discarded(title: &str, why: &str) -> String {
    format!("{title}: result discarded: {why}. Nothing was written.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::{ReviewId, ReviewKey, ReviewSourceId};

    fn scope(review: &str, head: &str) -> ReviewScope {
        ReviewScope {
            key: ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new(review)),
            base_revision: "aaa".to_owned(),
            head_revision: head.to_owned(),
        }
    }

    fn started() -> Started {
        Started {
            visit: 7,
            scope: scope("main..topic", "bbb"),
            comparison: ComparisonId::new("c/1"),
        }
    }

    #[test]
    fn a_result_is_wanted_only_at_the_comparison_the_run_was_started_on() {
        let started = started();
        let same = ComparisonId::new("c/1");
        assert_eq!(
            still_wanted(&started, 7, Some(&started.scope), Some(&same)),
            Ok(())
        );
        // Updated to newer revisions: same review, another head and comparison.
        assert_eq!(
            still_wanted(
                &started,
                7,
                Some(&scope("main..topic", "ccc")),
                Some(&ComparisonId::new("c/2"))
            ),
            Err("the review moved to a newer comparison")
        );
        // A mode toggle: same review and revisions, another comparison.
        assert_eq!(
            still_wanted(
                &started,
                7,
                Some(&started.scope),
                Some(&ComparisonId::new("c/tip"))
            ),
            Err("the review moved to a newer comparison")
        );
        // The comparison is not shown (being read again).
        assert_eq!(
            still_wanted(&started, 7, Some(&started.scope), None),
            Err("the review moved to a newer comparison")
        );
        assert_eq!(
            still_wanted(
                &started,
                7,
                Some(&scope("other..topic", "bbb")),
                Some(&same)
            ),
            Err("another review was opened")
        );
        // The same review opened again at the same pins is another visit.
        assert_eq!(
            still_wanted(&started, 8, Some(&started.scope), Some(&same)),
            Err("the review was opened again before its result arrived")
        );
        assert_eq!(
            still_wanted(&started, 7, None, None),
            Err("no review is open any more")
        );
    }

    #[test]
    fn the_status_says_what_a_run_added_and_what_it_did_not() {
        let mut done = Applied::default();
        assert_eq!(applied("Lint", &done), "Lint: nothing to add");
        done.findings.added = 3;
        done.marks.recorded = 2;
        assert_eq!(
            applied("Lint", &done),
            "Lint: added 3 findings, marked 2 files reviewed"
        );
        done.findings.added = 1;
        done.marks.recorded = 1;
        assert_eq!(
            applied("Lint", &done),
            "Lint: added 1 finding, marked 1 file reviewed"
        );
    }

    #[test]
    fn off_kept_refused_and_full_are_each_said_in_words() {
        let done = Applied {
            findings: Contributed {
                added: 1,
                kept: 2,
                full: 1,
                ..Contributed::default()
            },
            marks: MarkTally {
                off: 3,
                present: 1,
                ..MarkTally::default()
            },
            refused_total: 7,
            refused: vec!["finding 2: no such file".to_owned()],
        };
        let text = applied("Lint", &done);
        assert!(text.starts_with("Lint: added 1 finding"), "{text}");
        assert!(
            text.contains("2 it contributed earlier were left as they are"),
            "{text}"
        );
        assert!(
            text.contains("3 coverage marks were not recorded because coverage is off"),
            "{text}"
        );
        assert!(text.contains("1 file was already covered"), "{text}");
        assert!(
            text.contains("1 finding was not added: the draft holds as many as it can"),
            "{text}"
        );
        assert!(text.contains("7 items were refused for breaking the analyzer contract (the first 1 are listed: finding 2: no such file)"), "{text}");
        assert!(!text.contains("marked"), "{text}");
    }

    #[test]
    fn updates_withdrawals_what_was_left_and_held_files_are_counted_in_words() {
        let mut done = Applied::default();
        done.findings.updated = 2;
        done.findings.withdrawn = 1;
        assert_eq!(
            applied("Lint", &done),
            "Lint: updated 2 findings, withdrew 1 finding"
        );
        done.findings.left = 1;
        done.marks.held = 1;
        let text = applied("Lint", &done);
        assert!(
            text.contains("1 left as you have it (changed, removed or sent)"),
            "{text}"
        );
        assert!(
            text.contains("1 file you unreviewed was left unreviewed"),
            "{text}"
        );
        done.marks.held = 3;
        assert!(applied("Lint", &done).contains("3 files you unreviewed were left unreviewed"));
    }

    #[test]
    fn a_failure_and_a_discard_say_nothing_was_lost_or_written() {
        assert_eq!(
            failed("Lint", "it threw"),
            "Lint: failed: it threw. Your draft and the other plugins are untouched."
        );
        assert_eq!(
            discarded("Lint", "the review moved to a newer comparison"),
            "Lint: result discarded: the review moved to a newer comparison. Nothing was written."
        );
        assert!(running("Lint").contains("running in the background"));
    }
}
