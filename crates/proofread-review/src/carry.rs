use std::ops::RangeInclusive;

use crate::draft::{
    ComparisonContext, Destination, DraftError, FileContext, Finding, FindingTarget, LineContext,
    ReviewDraft, text_lines,
};
use crate::id::FindingId;
use crate::{ChangedFile, Comparison};
use proofread_comparison::Side;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnmatchedReason {
    FileGone,
    SideGone,
    LineChanged,
    Ambiguous,
}

impl UnmatchedReason {
    pub fn token(self) -> &'static str {
        match self {
            Self::FileGone => "file-gone",
            Self::SideGone => "side-gone",
            Self::LineChanged => "line-changed",
            Self::Ambiguous => "ambiguous",
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        [
            Self::FileGone,
            Self::SideGone,
            Self::LineChanged,
            Self::Ambiguous,
        ]
        .into_iter()
        .find(|reason| reason.token() == token)
    }

    pub fn explanation(self) -> &'static str {
        match self {
            Self::FileGone => "The file this was written on is no longer in this review.",
            Self::SideGone => "The side of the file this was written on is gone in this review.",
            Self::LineChanged => "The line this was written on changed or is gone in this review.",
            Self::Ambiguous => {
                "The line this was written on appears in more than one place in this review."
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CarriedPlace {
    Comparison,
    File(FileContext),
    Line {
        file: FileContext,
        line: LineContext,
        moved_from: Option<usize>,
        placed: bool,
    },
    Unmatched {
        file: Option<FileContext>,
        reason: UnmatchedReason,
        kept: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    against: ComparisonContext,
    place: CarriedPlace,
}

impl Carried {
    pub fn new(against: ComparisonContext, place: CarriedPlace) -> Self {
        Self { against, place }
    }

    pub fn against(&self) -> &ComparisonContext {
        &self.against
    }

    pub fn place(&self) -> &CarriedPlace {
        &self.place
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown<'a> {
    Comparison,
    File(&'a FileContext),
    Line(&'a FileContext, &'a LineContext),
    Unmatched(Option<&'a FileContext>),
}

impl Finding {
    pub fn carried(&self) -> Option<&Carried> {
        self.carried.as_ref()
    }

    pub fn shown(&self) -> Shown<'_> {
        match self.carried.as_ref().map(Carried::place) {
            None => match self.target() {
                FindingTarget::File(file) => Shown::File(file),
                FindingTarget::Line(file, line) => Shown::Line(file, line),
                _ => Shown::Comparison,
            },
            Some(CarriedPlace::Comparison) => Shown::Comparison,
            Some(CarriedPlace::File(file)) => Shown::File(file),
            Some(CarriedPlace::Line { file, line, .. }) => Shown::Line(file, line),
            Some(CarriedPlace::Unmatched { file, .. }) => Shown::Unmatched(file.as_ref()),
        }
    }

    pub fn shown_file(&self) -> Option<&FileContext> {
        match self.shown() {
            Shown::Comparison => None,
            Shown::File(file) | Shown::Line(file, _) => Some(file),
            Shown::Unmatched(file) => file,
        }
    }

    pub fn is_unmatched(&self) -> bool {
        matches!(
            self.carried.as_ref().map(Carried::place),
            Some(CarriedPlace::Unmatched { .. })
        )
    }

    pub fn unmatched_reason(&self) -> Option<UnmatchedReason> {
        match self.carried.as_ref().map(Carried::place) {
            Some(CarriedPlace::Unmatched { reason, .. }) => Some(*reason),
            _ => None,
        }
    }

    pub fn is_kept_unmatched(&self) -> bool {
        matches!(
            self.carried.as_ref().map(Carried::place),
            Some(CarriedPlace::Unmatched { kept: true, .. })
        )
    }
}

fn resolve_file<'a>(comparison: &'a Comparison, was: &FileContext) -> Option<&'a ChangedFile> {
    if let Some(same) = comparison.file(was.file()) {
        return Some(same);
    }
    let files = comparison.files().iter();
    // A file added in one comparison and changed in the other has another id.
    files
        .clone()
        .find(|file| file.path() == was.path())
        .or_else(|| {
            files.clone().find(|file| {
                let (Some(original), Some(modified)) =
                    (file.original().version(), file.modified().version())
                else {
                    return false;
                };
                original.path() == was.path() && modified.path() != original.path()
            })
        })
}

fn side_lines(file: &ChangedFile, side: Side) -> Option<Vec<&str>> {
    let side = match side {
        Side::Original => file.original(),
        Side::Modified => file.modified(),
    };
    text_lines(side)
}

/// The one-based number the last line of `was` has in `to`, where everything
/// above it or everything below its first line is the same in both texts.
fn same_line(from: &[&str], to: &[&str], was: &LineContext) -> Option<usize> {
    let above = from.get(..was.line())?;
    if to.get(..was.line()) == Some(above) {
        return Some(was.line());
    }
    let below = from.get(was.first().checked_sub(1)?..)?;
    to.ends_with(below)
        .then(|| to.len() - below.len() + 1 + was.above().len())
}

/// Like [`carry`], for a finding written on `from`, which is at hand: a line
/// whose text stands in several places is still followed to its own.
pub fn carry_between(
    finding: &Finding,
    from: &Comparison,
    to: &Comparison,
    against: ComparisonContext,
) -> Carried {
    let followed = || {
        let Anchor::Line(was, line) = finding.shown_anchor() else {
            return None;
        };
        let before = resolve_file(from, was)?;
        let file = resolve_file(to, was)?;
        let number = same_line(
            &side_lines(before, line.side())?,
            &side_lines(file, line.side())?,
            line,
        )?;
        Some(CarriedPlace::Line {
            file: FileContext::of(file),
            line: anchor_at(to, file, line, number)?,
            moved_from: (number != line.line()).then_some(line.line()),
            placed: false,
        })
    };
    match followed() {
        Some(place) => Carried::new(against, place),
        None => carry(finding, to, against),
    }
}

enum Found {
    One(usize),
    None,
    Several,
    NoText,
}

fn find_line(file: &ChangedFile, anchor: &LineContext) -> Found {
    let side = match anchor.side() {
        Side::Original => file.original(),
        Side::Modified => file.modified(),
    };
    match text_lines(side) {
        Some(lines) => find_among(lines, anchor),
        None => Found::NoText,
    }
}

fn find_among<'a>(lines: impl IntoIterator<Item = &'a str>, anchor: &LineContext) -> Found {
    let clip = |text: &str| {
        text.chars()
            .take(crate::draft::MAX_LINE_CHARS)
            .collect::<String>()
    };
    let lines: Vec<String> = lines.into_iter().map(clip).collect();
    let before = anchor.before();
    let above = anchor.above();
    let after = anchor.after();
    let mut hits = lines.iter().enumerate().filter(|(index, text)| {
        text.as_str() == anchor.text()
            && *index >= before.len() + above.len()
            && lines[*index - above.len()..*index] == *above
            && lines[*index - above.len() - before.len()..*index - above.len()] == *before
            && lines.len() >= *index + 1 + after.len()
            && lines[*index + 1..*index + 1 + after.len()] == *after
    });
    match (hits.next(), hits.next()) {
        (None, _) => Found::None,
        (Some((index, _)), None) => Found::One(index),
        (Some(_), Some(_)) => Found::Several,
    }
}

/// The one-based number of the line, or of the last of a run, in another text of the file, where it and
/// the lines around it are found at exactly one place.
pub fn line_in_text(text: &str, anchor: &LineContext) -> Option<usize> {
    match find_among(text.lines(), anchor) {
        Found::One(index) => Some(index + 1),
        _ => None,
    }
}

/// As many lines as `was` has, of which `line` is the last.
fn anchor_at(
    comparison: &Comparison,
    file: &ChangedFile,
    was: &LineContext,
    line: usize,
) -> Option<LineContext> {
    let first = line.checked_sub(was.above().len())?;
    match FindingTarget::lines(comparison, file.id(), was.side(), first..=line)? {
        FindingTarget::Line(_, context) => Some(context),
        _ => None,
    }
}

pub fn carry(finding: &Finding, comparison: &Comparison, against: ComparisonContext) -> Carried {
    let place = match finding.shown_anchor() {
        Anchor::Comparison => CarriedPlace::Comparison,
        Anchor::File(was) => match resolve_file(comparison, was) {
            Some(file) => CarriedPlace::File(FileContext::of(file)),
            None => CarriedPlace::Unmatched {
                file: None,
                reason: UnmatchedReason::FileGone,
                kept: finding.is_kept_unmatched(),
            },
        },
        Anchor::Line(was, line) => {
            let kept = finding.is_kept_unmatched();
            match resolve_file(comparison, was) {
                None => CarriedPlace::Unmatched {
                    file: None,
                    reason: UnmatchedReason::FileGone,
                    kept,
                },
                Some(file) => {
                    let context = FileContext::of(file);
                    let unmatched = |reason| CarriedPlace::Unmatched {
                        file: Some(context.clone()),
                        reason,
                        kept,
                    };
                    match find_line(file, line) {
                        Found::NoText => unmatched(UnmatchedReason::SideGone),
                        Found::None => unmatched(UnmatchedReason::LineChanged),
                        Found::Several => unmatched(UnmatchedReason::Ambiguous),
                        Found::One(index) => {
                            let number = index + 1;
                            match anchor_at(comparison, file, line, number) {
                                Some(found) => CarriedPlace::Line {
                                    file: context.clone(),
                                    line: found,
                                    moved_from: (number != line.line()).then_some(line.line()),
                                    placed: false,
                                },
                                None => unmatched(UnmatchedReason::LineChanged),
                            }
                        }
                    }
                }
            }
        }
    };
    Carried::new(against, place)
}

/// `finding` as it stands on `part`, some of the commits of the change `whole`
/// that it is placed on: where it was written if that is there. `None` where
/// `part` does not hold its line.
pub fn seen_in(finding: &Finding, whole: &Comparison, part: &Comparison) -> Option<Finding> {
    let mut seen = finding.clone();
    let against = finding.written_against();
    if against.comparison() == part.id() {
        seen.carried = None;
        return Some(seen);
    }
    // An unmatched finding's line number is not one of `whole`, so only the
    // text around it can find its line.
    let mut carried = if finding.is_unmatched() {
        carry(finding, part, against.clone())
    } else {
        carry_between(finding, whole, part, against.clone())
    };
    match &mut carried.place {
        CarriedPlace::Unmatched { .. } => return None,
        CarriedPlace::Line { moved_from, .. } => *moved_from = None,
        _ => {}
    }
    seen.carried = Some(carried);
    Some(seen)
}

enum Anchor<'a> {
    Comparison,
    File(&'a FileContext),
    Line(&'a FileContext, &'a LineContext),
}

impl Finding {
    fn shown_anchor(&self) -> Anchor<'_> {
        if let Some(carried) = &self.carried {
            match carried.place() {
                CarriedPlace::Comparison => return Anchor::Comparison,
                CarriedPlace::File(file) => return Anchor::File(file),
                CarriedPlace::Line { file, line, .. } => return Anchor::Line(file, line),
                CarriedPlace::Unmatched { .. } => {}
            }
        }
        match self.target() {
            FindingTarget::File(file) => Anchor::File(file),
            FindingTarget::Line(file, line) => Anchor::Line(file, line),
            _ => Anchor::Comparison,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CarryReport {
    pub in_place: usize,
    pub moved: usize,
    pub unmatched: usize,
    pub released: usize,
}

impl ReviewDraft {
    pub fn carry_forward(
        &mut self,
        comparison: &Comparison,
        against: &ComparisonContext,
    ) -> CarryReport {
        let mut report = CarryReport::default();
        let left_out = self.left_out.get(&Destination::Forge);
        for finding in &mut self.findings {
            let was_placed = !finding.is_unmatched();
            let carried = carry(finding, comparison, against.clone());
            match carried.place() {
                CarriedPlace::Unmatched { .. } => {
                    report.unmatched += 1;
                    if was_placed && !left_out.is_some_and(|left| left.contains(finding.id())) {
                        report.released += 1;
                    }
                }
                CarriedPlace::Line {
                    moved_from: Some(_),
                    ..
                } => report.moved += 1,
                _ => report.in_place += 1,
            }
            finding.carried = Some(carried);
        }
        report
    }

    /// Places the findings written on `from`, a part of the review, on the
    /// whole of it. Returns whether there were any.
    pub fn carry_out_of(
        &mut self,
        from: &Comparison,
        whole: &Comparison,
        against: &ComparisonContext,
    ) -> bool {
        let mut any = false;
        for finding in &mut self.findings {
            if finding.carried.is_none() && finding.written_against().comparison() == from.id() {
                finding.carried = Some(carry_between(finding, from, whole, against.clone()));
                any = true;
            }
        }
        any
    }

    pub fn keep_unmatched(&mut self, id: &FindingId) -> Result<(), DraftError> {
        let finding = self.finding_mut(id)?;
        match finding.carried.as_mut().map(|carried| &mut carried.place) {
            Some(CarriedPlace::Unmatched { kept, .. }) => {
                *kept = true;
                Ok(())
            }
            _ => Err(DraftError::Missing),
        }
    }

    pub fn place_on_lines(
        &mut self,
        id: &FindingId,
        comparison: &Comparison,
        against: &ComparisonContext,
        file: &crate::id::FileId,
        side: Side,
        lines: RangeInclusive<usize>,
    ) -> Result<(), DraftError> {
        let Some(FindingTarget::Line(file_context, anchor)) =
            FindingTarget::lines(comparison, file, side, lines)
        else {
            return Err(DraftError::Missing);
        };
        let finding = self.finding_mut(id)?;
        if !finding.is_unmatched() {
            return Err(DraftError::Missing);
        }
        finding.carried = Some(Carried::new(
            against.clone(),
            CarriedPlace::Line {
                file: file_context,
                line: anchor,
                moved_from: None,
                placed: true,
            },
        ));
        Ok(())
    }

    pub fn restore_carried(&mut self, id: &FindingId, carried: Carried) -> Result<(), DraftError> {
        self.finding_mut(id)?.carried = Some(carried);
        Ok(())
    }

    fn finding_mut(&mut self, id: &FindingId) -> Result<&mut Finding, DraftError> {
        self.findings
            .iter_mut()
            .find(|finding| finding.id() == id)
            .ok_or(DraftError::Missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::{Delivered, Inclusion};
    use crate::id::{ComparisonId, FileId, ReviewId, ReviewSourceId, SnapshotId};
    use crate::{Content, FileSide, Snapshot};

    fn file(
        id: &str,
        original: Option<(&str, &str)>,
        modified: Option<(&str, &str)>,
    ) -> ChangedFile {
        let side = |side: Option<(&str, &str)>| match side {
            Some((path, text)) => FileSide::present(path, Content::text(text)),
            None => FileSide::Missing,
        };
        ChangedFile::new(FileId::new(id), side(original), side(modified))
    }

    fn comparison(tag: &str, files: Vec<ChangedFile>) -> Comparison {
        Comparison::new(
            ComparisonId::new(format!("c/{tag}")),
            Snapshot::new(SnapshotId::new(format!("o{tag}")), "base"),
            Snapshot::new(SnapshotId::new(format!("m{tag}")), "head"),
            files,
        )
    }

    fn context(comparison: &Comparison, revision: &str) -> ComparisonContext {
        ComparisonContext::new(
            comparison,
            format!("base-{revision}"),
            format!("head-{revision}"),
        )
    }

    const BEFORE: &str = "a\nb\nc\nd\ne\nf\ng\n";

    #[test]
    fn a_line_is_found_in_another_text_only_at_exactly_one_place() {
        let first = first();
        let FindingTarget::Line(_, anchor) =
            FindingTarget::line(&first, first.files()[0].id(), Side::Modified, 4)
                .expect("the line")
        else {
            panic!("a line target");
        };
        assert_eq!((anchor.text(), anchor.line()), ("d", 4));
        for (text, place) in [
            (BEFORE.to_owned(), Some(4)),
            (BEFORE.replace('\n', "\r\n"), Some(4)),
            (format!("new\n{BEFORE}"), Some(5)),
            (format!("{BEFORE}{BEFORE}"), None),
            (BEFORE.replace('d', "D"), None),
            (BEFORE.replace('c', "C"), None),
            (String::new(), None),
        ] {
            assert_eq!(line_in_text(&text, &anchor), place, "{text:?}");
        }
    }

    fn first() -> Comparison {
        comparison(
            "1",
            vec![file(
                "src/x.txt",
                Some(("src/x.txt", "old\n")),
                Some(("src/x.txt", BEFORE)),
            )],
        )
    }

    #[test]
    fn a_run_is_followed_only_while_every_line_of_it_is_the_same() {
        let from = first();
        let target =
            FindingTarget::lines(&from, &FileId::new("src/x.txt"), Side::Modified, 3..=5).unwrap();
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        let id = draft.add("c to e", context(&from, "1"), target).unwrap();
        let finding = draft.finding(&id).unwrap();
        let to = |text: &str| comparison("2", vec![file_of("src/x.txt", text)]);
        let place = |carried: Carried| match carried.place() {
            CarriedPlace::Line {
                line, moved_from, ..
            } => Some((line.first(), line.line(), *moved_from)),
            _ => None,
        };
        for (text, expected) in [
            (BEFORE.to_owned(), Some((3, 5, None))),
            (format!("new\n{BEFORE}"), Some((4, 6, Some(5)))),
            (BEFORE.replace('c', "C"), None),
            (BEFORE.replace('d', "D"), None),
            (BEFORE.replace("d\n", ""), None),
            (format!("{BEFORE}{BEFORE}"), None),
        ] {
            let next = to(&text);
            assert_eq!(
                place(carry(finding, &next, context(&next, "2"))),
                expected,
                "{text:?}"
            );
        }
        // With the text it was written on at hand, a repeated run is its own.
        let next = to(&format!("a\nb\nc\nd\ne\nf\ng\n{BEFORE}"));
        assert_eq!(
            place(carry_between(finding, &from, &next, context(&next, "2"))),
            Some((3, 5, None))
        );
        let next = to(&format!("{BEFORE}{BEFORE}").replacen('a', "A", 1));
        assert_eq!(
            place(carry_between(finding, &from, &next, context(&next, "2"))),
            Some((10, 12, Some(5)))
        );
    }

    /// A draft with a comparison, a file, and a line finding on `d` (line 4).
    fn written() -> (ReviewDraft, FindingId, FindingId, FindingId) {
        let first = first();
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        let against = context(&first, "1");
        let line =
            FindingTarget::line(&first, &FileId::new("src/x.txt"), Side::Modified, 4).unwrap();
        let line = draft.add("on a line", against.clone(), line).unwrap();
        let file = FindingTarget::file(&first, &FileId::new("src/x.txt")).unwrap();
        let file = draft.add("on a file", against.clone(), file).unwrap();
        let all = draft
            .add("on all", against, FindingTarget::Comparison)
            .unwrap();
        (draft, line, file, all)
    }

    fn carried_to(draft: &mut ReviewDraft, text: &str) -> (Comparison, CarryReport) {
        let next = comparison(
            "2",
            vec![file(
                "src/x.txt",
                Some(("src/x.txt", "old\n")),
                Some(("src/x.txt", text)),
            )],
        );
        let report = draft.carry_forward(&next, &context(&next, "2"));
        (next, report)
    }

    #[test]
    fn an_unchanged_line_stays_where_it_was_and_the_original_context_is_untouched() {
        let (mut draft, line, file, all) = written();
        let original = draft.finding(&line).unwrap().clone();
        let (_, report) = carried_to(&mut draft, BEFORE);
        assert_eq!(
            report,
            CarryReport {
                in_place: 3,
                moved: 0,
                unmatched: 0,
                released: 0
            }
        );
        let finding = draft.finding(&line).unwrap();
        let Shown::Line(_, found) = finding.shown() else {
            panic!("a line")
        };
        assert_eq!(found.line(), 4);
        assert_eq!(
            finding.target(),
            original.target(),
            "the original anchor is unchanged"
        );
        assert_eq!(finding.written_against(), original.written_against());
        assert_eq!(finding.id(), original.id());
        assert_eq!(finding.text(), original.text());
        assert!(matches!(
            draft.finding(&file).unwrap().shown(),
            Shown::File(_)
        ));
        assert_eq!(draft.finding(&all).unwrap().shown(), Shown::Comparison);
    }

    #[test]
    fn a_finding_written_on_one_commit_is_placed_on_the_whole_change() {
        let one = comparison(
            "one",
            vec![file(
                "changed",
                Some(("x", "}\n}\n")),
                Some(("x", "}\n}\n}\nx\n")),
            )],
        );
        // The file is added by the whole change, so it has another id there.
        let whole = |text| comparison("whole", vec![file("added", None, Some(("x", text)))]);
        let placed = |text, line| {
            let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
            let target =
                FindingTarget::line(&one, &FileId::new("changed"), Side::Modified, line).unwrap();
            let id = draft.add("here", context(&one, "one"), target).unwrap();
            let whole = whole(text);
            assert!(draft.carry_out_of(&one, &whole, &context(&whole, "whole")));
            assert!(
                !draft.carry_out_of(&one, &whole, &context(&whole, "whole")),
                "it is placed once"
            );
            match draft.finding(&id).unwrap().shown() {
                Shown::Line(file, line) => Some((file.file().as_str().to_owned(), line.line())),
                _ => None,
            }
        };
        let at = |line| Some(("added".to_owned(), line));
        assert_eq!(placed("}\n}\n}\nx\n", 2), at(2), "one of several alike");
        assert_eq!(placed("}\n}\n}\ny\n", 2), at(2), "all above it is the same");
        assert_eq!(placed("new\n}\n}\n}\nx\n", 2), at(3), "all below it is");
        assert_eq!(placed("}\n}\n}\ny\n", 4), None, "a later commit changed it");
    }

    #[test]
    fn a_finding_is_seen_on_the_commits_that_hold_its_line() {
        let part = |tag: &str, text| {
            comparison(tag, vec![file("x", Some(("x", "a\n")), Some(("x", text)))])
        };
        let (one, two) = (part("one", "a\nb\n"), part("two", "a\nB\n"));
        let whole = part("whole", "a\nB\n");
        let mut draft = ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        let line = |on| FindingTarget::line(on, &FileId::new("x"), Side::Modified, 2).unwrap();
        let early = draft.add("b", context(&one, "one"), line(&one)).unwrap();
        let late = draft
            .add("B", context(&whole, "whole"), line(&whole))
            .unwrap();
        draft.carry_out_of(&one, &whole, &context(&whole, "whole"));
        let early = draft.finding(&early).unwrap();
        let late = draft.finding(&late).unwrap();
        assert!(early.is_unmatched(), "the review no longer has the line");
        let seen = |finding, part| {
            seen_in(finding, &whole, part).map(|seen| match seen.shown() {
                Shown::Line(_, line) => line.line(),
                _ => 0,
            })
        };
        assert_eq!((seen(early, &one), seen(early, &two)), (Some(2), None));
        assert_eq!((seen(late, &one), seen(late, &two)), (None, Some(2)));
    }

    #[test]
    fn a_line_found_at_another_number_is_moved_and_says_from_where() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "new1\nnew2\na\nb\nc\nd\ne\nf\ng\n");
        let finding = draft.finding(&line).unwrap();
        let Some(CarriedPlace::Line {
            line: found,
            moved_from,
            ..
        }) = finding.carried().map(Carried::place)
        else {
            panic!("matched");
        };
        assert_eq!(found.line(), 6);
        assert_eq!(*moved_from, Some(4));
        assert!(!finding.is_unmatched());
    }

    #[test]
    fn an_edited_line_is_unmatched_and_never_attached_to_a_near_miss() {
        let (mut draft, line, _, _) = written();
        let (_, report) = carried_to(&mut draft, "a\nb\nc\nD changed\ne\nf\ng\n");
        assert_eq!(report.unmatched, 1);
        let finding = draft.finding(&line).unwrap();
        assert!(finding.is_unmatched());
        assert_eq!(
            finding.unmatched_reason(),
            Some(UnmatchedReason::LineChanged)
        );
        assert!(
            matches!(finding.target(), FindingTarget::Line(_, anchor) if anchor.text() == "d" && anchor.line() == 4)
        );
        assert!(matches!(finding.shown(), Shown::Unmatched(Some(_))));
    }

    #[test]
    fn a_line_whose_context_changed_is_not_matched_even_if_its_text_remains() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "a\nb\nX\nd\ne\nf\ng\n");
        assert!(draft.finding(&line).unwrap().is_unmatched());
    }

    #[test]
    fn a_line_and_context_found_in_several_places_is_ambiguous() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "a\nb\nc\nd\ne\nf\ng\na\nb\nc\nd\ne\nf\ng\n");
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::Ambiguous)
        );
    }

    #[test]
    fn a_deleted_file_flags_its_findings_and_removes_none() {
        let (mut draft, line, file, all) = written();
        let next = comparison("2", vec![file_other()]);
        let report = draft.carry_forward(&next, &context(&next, "2"));
        assert_eq!(report.unmatched, 2);
        assert_eq!(draft.findings().len(), 3);
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::FileGone)
        );
        assert_eq!(
            draft.finding(&file).unwrap().unmatched_reason(),
            Some(UnmatchedReason::FileGone)
        );
        assert_eq!(draft.finding(&file).unwrap().shown_file(), None);
        assert_eq!(draft.finding(&all).unwrap().shown(), Shown::Comparison);
    }

    fn file_other() -> ChangedFile {
        file("other.txt", None, Some(("other.txt", "x\n")))
    }

    #[test]
    fn a_rename_is_followed_only_when_the_comparison_records_it() {
        let (mut draft, line, file_finding, _) = written();
        let renamed = comparison(
            "2",
            vec![file(
                "src/y.txt",
                Some(("src/x.txt", BEFORE)),
                Some(("src/y.txt", BEFORE)),
            )],
        );
        draft.carry_forward(&renamed, &context(&renamed, "2"));
        let finding = draft.finding(&line).unwrap();
        let Shown::Line(followed, found) = finding.shown() else {
            panic!("followed the rename")
        };
        assert_eq!(followed.path(), "src/y.txt");
        assert_eq!(found.line(), 4);
        assert!(
            matches!(draft.finding(&file_finding).unwrap().shown(), Shown::File(f) if f.path() == "src/y.txt")
        );

        let (mut draft, line, _, _) = written();
        let unrelated = comparison(
            "3",
            vec![file("src/y.txt", None, Some(("src/y.txt", BEFORE)))],
        );
        draft.carry_forward(&unrelated, &context(&unrelated, "3"));
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::FileGone)
        );
    }

    #[test]
    fn a_side_that_no_longer_has_text_is_said_so() {
        let (mut draft, line, _, _) = written();
        let next = comparison(
            "2",
            vec![file("src/x.txt", Some(("src/x.txt", "old\n")), None)],
        );
        draft.carry_forward(&next, &context(&next, "2"));
        assert_eq!(
            draft.finding(&line).unwrap().unmatched_reason(),
            Some(UnmatchedReason::SideGone)
        );
    }

    #[test]
    fn the_reviewer_may_keep_place_or_remove_an_unmatched_finding() {
        let (mut draft, line, file, _) = written();
        let (next, _) = carried_to(&mut draft, "a\nb\nc\nD\ne\nf\ng\n");
        assert!(draft.keep_unmatched(&file).is_err());

        draft.keep_unmatched(&line).unwrap();
        assert!(draft.finding(&line).unwrap().is_kept_unmatched());
        assert!(draft.finding(&line).unwrap().is_unmatched());

        let against = context(&next, "2");
        draft
            .place_on_lines(
                &line,
                &next,
                &against,
                &FileId::new("src/x.txt"),
                Side::Modified,
                4..=4,
            )
            .unwrap();
        let finding = draft.finding(&line).unwrap();
        let Some(CarriedPlace::Line {
            line: now, placed, ..
        }) = finding.carried().map(Carried::place)
        else {
            panic!("placed");
        };
        assert_eq!((now.text(), now.line(), *placed), ("D", 4, true));
        assert!(!finding.is_unmatched());
        assert!(matches!(finding.target(), FindingTarget::Line(_, anchor) if anchor.text() == "d"));

        draft.remove(&line).expect("removed on request");
        assert!(draft.finding(&line).is_none());
    }

    #[test]
    fn a_later_update_looks_for_the_line_where_it_was_last_found() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "new\na\nb\nc\nd\ne\nf\ng\n");
        carried_to(&mut draft, "newer\nb\nc\nd\ne\nf\ng\n");
        let Some(CarriedPlace::Line {
            line: found,
            moved_from,
            ..
        }) = draft.finding(&line).unwrap().carried().map(Carried::place)
        else {
            panic!("still matched");
        };
        assert_eq!((found.line(), *moved_from), (4, Some(5)));
    }

    #[test]
    fn a_finding_unmatched_once_can_be_found_again_by_what_it_was_written_on() {
        let (mut draft, line, _, _) = written();
        carried_to(&mut draft, "a\nb\nc\nD\ne\nf\ng\n");
        assert!(draft.finding(&line).unwrap().is_unmatched());
        carried_to(&mut draft, BEFORE);
        assert!(!draft.finding(&line).unwrap().is_unmatched());
    }

    #[test]
    fn a_finding_that_lost_its_place_leaves_the_forge_selection_but_not_the_handoff() {
        use crate::submission::{Submission, SubmittedPlace, Verdict};
        let none = Delivered::none();
        let (mut draft, line, file, all) = written();
        assert_eq!(draft.selected(Destination::Forge, &none).len(), 3);
        let (_, report) = carried_to(&mut draft, "a\nb\nc\nD changed\ne\nf\ng\n");
        assert_eq!(report.unmatched, 1);
        assert_eq!(
            report.released, 1,
            "the unplaced line is no longer in the forge selection"
        );
        assert_eq!(
            draft.inclusion(Destination::Forge, &line, &none),
            Some(Inclusion::Unplaced)
        );
        assert!(draft.is_selected(Destination::Forge, &file, &none));
        assert!(draft.is_selected(Destination::Forge, &all, &none));
        assert!(
            draft.is_selected(Destination::Handoff, &line, &none),
            "a handoff quotes what it was written on"
        );
        assert_eq!(
            draft.put_in(Destination::Forge, &line, &none),
            Err(DraftError::Unplaced),
            "an unplaced line is not put in for inline publication"
        );
        draft.keep_unmatched(&line).unwrap();
        assert_eq!(
            draft.put_in(Destination::Forge, &line, &none),
            Err(DraftError::Unplaced)
        );
        let submission = Submission::of_draft(
            &draft,
            Destination::Forge,
            &Delivered::none(),
            Verdict::Comment,
            "b",
            "h",
        )
        .unwrap();
        assert_eq!(
            submission.findings().len(),
            2,
            "the file and the comparison"
        );
        assert!(matches!(
            submission.findings()[0].place(),
            SubmittedPlace::File { path } if path == "src/x.txt"
        ));
        let next = comparison(
            "2",
            vec![file_of("src/x.txt", "a\nb\nc\nD changed\ne\nf\ng\n")],
        );
        draft
            .place_on_lines(
                &line,
                &next,
                &context(&next, "2"),
                &FileId::new("src/x.txt"),
                Side::Modified,
                4..=4,
            )
            .unwrap();
        let placed = Submission::of_draft(
            &draft,
            Destination::Forge,
            &Delivered::none(),
            Verdict::Comment,
            "b",
            "h",
        )
        .unwrap();
        assert!(matches!(
            placed.findings()[0].place(),
            SubmittedPlace::Line {
                line: 4,
                side: Side::Modified,
                moved_from: None,
                ..
            }
        ));
    }

    #[test]
    fn what_was_left_out_of_each_destination_survives_an_update() {
        let none = Delivered::none();
        let (mut draft, line, file, all) = written();
        draft.leave_out(Destination::Forge, &file).unwrap();
        draft.leave_out(Destination::Handoff, &all).unwrap();
        draft.leave_out(Destination::Forge, &line).unwrap();
        let (_, report) = carried_to(&mut draft, "a\nb\nc\nD changed\ne\nf\ng\n");
        assert_eq!(report.unmatched, 1);
        assert_eq!(report.released, 0, "it was not in the forge selection");
        assert_eq!(
            draft.inclusion(Destination::Forge, &file, &none),
            Some(Inclusion::LeftOut)
        );
        assert_eq!(
            draft.inclusion(Destination::Handoff, &all, &none),
            Some(Inclusion::LeftOut)
        );
        assert!(draft.is_selected(Destination::Forge, &all, &none));
        assert!(draft.is_selected(Destination::Handoff, &file, &none));
        assert_eq!(draft.saved_left_out().count(), 2);
    }

    #[test]
    fn a_moved_line_is_sent_at_its_new_line_and_says_where_it_was() {
        use crate::submission::{Submission, SubmittedPlace, Verdict};
        let (mut draft, _, _, _) = written();
        let (_, report) = carried_to(&mut draft, "new\na\nb\nc\nd\ne\nf\ng\n");
        assert_eq!(report.moved, 1);
        let submission = Submission::of_draft(
            &draft,
            Destination::Forge,
            &Delivered::none(),
            Verdict::Comment,
            "b",
            "h",
        )
        .unwrap();
        assert_eq!(
            submission.findings()[0].place(),
            &SubmittedPlace::Line {
                path: "src/x.txt".to_owned(),
                side: Side::Modified,
                first: 5,
                line: 5,
                moved_from: Some(4),
            }
        );
    }

    fn file_of(path: &str, text: &str) -> ChangedFile {
        file(path, Some((path, "old\n")), Some((path, text)))
    }
}
