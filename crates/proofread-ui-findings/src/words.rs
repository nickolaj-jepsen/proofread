//! How a finding is worded on its card and wherever else it is named: where it
//! is, what an update did to it, what it was written on and whose words they
//! are now.

use proofread_comparison::Side;
use proofread_review::{Carried, CarriedPlace, Finding, FindingTarget, Shown};

/// Where a finding is, in words: the same phrase the card, the draft list and
/// the composer use. After an update it says where the finding is in the review
/// now, or what it was written on when that place could not be found.
pub fn place(finding: &Finding) -> String {
    match finding.shown() {
        Shown::Comparison => "the whole comparison".to_owned(),
        Shown::File(file) => format!("file {}", file.path()),
        Shown::Line(file, line) => {
            let mut text = format!(
                "line {} of {} ({} side)",
                line.line(),
                file.path(),
                side_word(line.side())
            );
            if let Some(CarriedPlace::Line {
                moved_from: Some(from),
                ..
            }) = finding.carried().map(Carried::place)
            {
                text.push_str(&format!(", moved from line {from}"));
            }
            text
        }
        Shown::Unmatched(_) => match finding.target() {
            FindingTarget::Line(file, line) => format!(
                "line {} of {} ({} side), not found in the updated review",
                line.line(),
                file.path(),
                side_word(line.side())
            ),
            FindingTarget::File(file) => {
                format!("file {}, no longer in this review", file.path())
            }
            _ => "an unknown place".to_owned(),
        },
    }
}

/// What an update did to a finding, in plain words, when it did anything a
/// reader must know: where the line went, or why it could not be found, with
/// what the line said when it was written.
pub fn update_note(finding: &Finding) -> Option<String> {
    let reason = finding.unmatched_reason()?;
    let mut text = reason.explanation().to_owned();
    if let FindingTarget::Line(_, line) = finding.target() {
        text.push_str(&format!(" It said: {}", line.text()));
    }
    if finding.is_kept_unmatched() {
        text.push_str(" You kept it as it is.");
    }
    Some(text)
}

/// The revisions a finding was written on, when they are not the ones the
/// review stands on now. A review of uncommitted files (`of_files`) has no ids
/// worth naming.
pub(crate) fn written_on_note(finding: &Finding, of_files: bool) -> Option<String> {
    let carried = finding.carried()?;
    let was = finding.written_against();
    let now = carried.against();
    if was.base_revision() == now.base_revision() && was.head_revision() == now.head_revision() {
        return None;
    }
    if of_files {
        return Some("Written on an earlier version of the files".to_owned());
    }
    let short = |revision: &str| revision.chars().take(7).collect::<String>();
    Some(format!(
        "Written on {} → {}, the review is now at {} → {}",
        short(was.base_revision()),
        short(was.head_revision()),
        short(now.base_revision()),
        short(now.head_revision())
    ))
}

/// A side's name for a reader.
pub fn side_word(side: Side) -> &'static str {
    match side {
        Side::Original => "original",
        Side::Modified => "modified",
    }
}

/// What the reviewer did to a contributed finding since it arrived, when they
/// changed its words. Its attribution is kept.
pub fn edited_note(finding: &Finding) -> Option<String> {
    let origin = finding.origin()?;
    finding.edited_by_reviewer().then(|| {
        format!(
            "Edited by you since {}'s run {}; the words are now yours, and it is still \
             attributed to that run.",
            origin.title(),
            origin.run()
        )
    })
}

/// An action as the reviewer reads it: its name, and who provides it.
pub fn provided(title: &str, provider: &str) -> String {
    format!("{title} · from {provider} (plugin)")
}

#[cfg(test)]
mod tests {
    use proofread_review::{
        ComparisonContext, ComparisonId, FileContext, FileId, FindingId, LineContext, SnapshotId,
        UnmatchedReason,
    };

    use super::*;

    fn against(head: &str) -> ComparisonContext {
        ComparisonContext::restore(
            ComparisonId::new("c"),
            SnapshotId::new("a"),
            SnapshotId::new("b"),
            "aaaaaaaaaa",
            head,
        )
    }

    fn file() -> FileContext {
        FileContext::new(FileId::new("lib"), "src/lib.rs", None)
    }

    fn line(number: usize) -> LineContext {
        LineContext::new(Side::Modified, number, "let x = 1;", Vec::new(), Vec::new())
    }

    fn on_line() -> Finding {
        Finding::restore(
            FindingId::new("f"),
            "Why?",
            against("bbbbbbbbbb"),
            FindingTarget::Line(file(), line(3)),
        )
        .expect("a finding")
    }

    #[test]
    fn a_line_finding_is_placed_by_line_path_and_side() {
        assert_eq!(place(&on_line()), "line 3 of src/lib.rs (modified side)");
    }

    #[test]
    fn a_line_an_update_moved_says_where_it_was() {
        let moved = on_line().with_carried(Carried::new(
            against("cccccccccc"),
            CarriedPlace::Line {
                file: file(),
                line: line(5),
                moved_from: Some(3),
                placed: false,
            },
        ));
        assert_eq!(
            place(&moved),
            "line 5 of src/lib.rs (modified side), moved from line 3"
        );
    }

    #[test]
    fn an_unmatched_line_is_placed_where_it_was_written() {
        let unmatched = on_line().with_carried(Carried::new(
            against("cccccccccc"),
            CarriedPlace::Unmatched {
                file: Some(file()),
                reason: UnmatchedReason::LineChanged,
                kept: false,
            },
        ));
        assert_eq!(
            place(&unmatched),
            "line 3 of src/lib.rs (modified side), not found in the updated review"
        );
    }

    #[test]
    fn an_action_is_named_with_its_plugin() {
        assert_eq!(
            provided("Mark as nit", "Example review tools"),
            "Mark as nit · from Example review tools (plugin)"
        );
    }
}
