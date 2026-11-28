//! Private findings in the workspace: which draft is open, how a finding is
//! worded for a reader, and the cards that show one.
//!
//! The draft belongs to one reviewer and one review, and it stays on this
//! device. Nothing here makes a request, submits anything, or marks a file
//! read: writing a finding is not a verdict and not coverage. The words the
//! interface uses say so where the reviewer writes and reads — a finding is
//! "private" and "not sent", and it is never called an issue or a bug, because
//! a finding may be a question, a note, or praise as well as a defect.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};
use proofread_review::{
    Carried, CarriedPlace, CarryReport, Comparison, ComparisonContext, Destination, DraftError,
    FileId, Finding, FindingId, FindingOrigin, FindingTarget, ReviewDraft, ReviewId,
    ReviewSourceId, RunRecord, Shown, Side,
};

use crate::drafts::DraftStore;
use crate::publications::{Journal, Ledger, Standing};

/// The words that say, wherever a finding is written or read, that it is the
/// reviewer's own and goes nowhere.
pub(crate) const PRIVATE_NOTE: &str = "Private finding · on this device only, not sent";

/// What every private finding says first; what became of it follows.
pub(crate) const PRIVATE_BASE: &str = "Private finding · on this device only";

/// What the history says about one finding, ready to draw: where it stands in a
/// phrase, and a line for each time it was sent, each attempt that is not
/// confirmed, and an edit made since.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) phrase: String,
    pub(crate) notes: Vec<String>,
}

/// The marks of every finding of the open draft.
pub(crate) type Marks = Rc<std::collections::BTreeMap<FindingId, Mark>>;

/// Which plugin run is contributing findings, and when.
pub(crate) struct Contributor {
    pub(crate) plugin: String,
    pub(crate) title: String,
    pub(crate) run: u64,
    pub(crate) at: u64,
}

/// What a plugin's findings became in the draft.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Contributed {
    /// Findings written to the draft.
    pub(crate) added: usize,
    /// Findings the plugin had already contributed here, left as they are.
    pub(crate) kept: usize,
    /// Findings not written because the draft holds as many as it can.
    pub(crate) full: usize,
    /// Findings the draft refused for another reason.
    pub(crate) refused: usize,
}

/// The review a draft belongs to, and the revisions it was pinned to.
///
/// It is derived from what the workspace shows and is the draft's key: a
/// different review is a different draft, and a review that moves to newer
/// revisions keeps its draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewScope {
    pub(crate) source: ReviewSourceId,
    pub(crate) review: ReviewId,
    pub(crate) base_revision: String,
    pub(crate) head_revision: String,
}

impl ReviewScope {
    pub(crate) fn same_review(&self, other: &Self) -> bool {
        self.source == other.source && self.review == other.review
    }
}

/// The draft a local branch comparison keeps: the repository's own source, and
/// a review named by the two branch names the reviewer chose.
///
/// The revisions are not part of the key: a review that moves to newer
/// revisions keeps its draft. Two repositories with the same branch names have
/// different sources, and two comparisons in one repository have different
/// reviews.
pub(crate) fn branch_draft_key(
    repository: &str,
    base_name: &str,
    head_name: &str,
) -> (ReviewSourceId, ReviewId) {
    (
        ReviewSourceId::new(format!("git/{repository}")),
        ReviewId::new(format!("git/branch/{base_name}..{head_name}")),
    )
}

/// The draft the workspace has open, and what the reviewer last learned about
/// keeping it.
#[derive(Default)]
pub(crate) struct Findings {
    store: Option<DraftStore>,
    scope: Option<ReviewScope>,
    draft: Option<ReviewDraft>,
    panel_open: bool,
    notice: Option<String>,
    /// What this device sent from the open review, apart from the originals.
    ledger: Ledger,
}

impl Findings {
    pub(crate) fn with_store(store: Option<DraftStore>, journal: Journal) -> Self {
        Self {
            store,
            ledger: Ledger::new(journal),
            ..Self::default()
        }
    }

    /// What was sent from the open review.
    pub(crate) fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub(crate) fn ledger_mut(&mut self) -> &mut Ledger {
        &mut self.ledger
    }

    /// The marks of the open draft's findings, from what the history says.
    pub(crate) fn marks(&self) -> Marks {
        let marks = self
            .draft
            .iter()
            .flat_map(|draft| draft.findings())
            .map(|finding| {
                let standing = self.ledger.standing(finding.id());
                (
                    finding.id().clone(),
                    Mark {
                        phrase: standing.phrase(),
                        notes: standing.notes(finding.text()),
                    },
                )
            })
            .collect();
        Rc::new(marks)
    }

    /// How one finding stands: private, sent, edited since, or not confirmed.
    pub(crate) fn standing(&self, id: &FindingId) -> Standing {
        self.ledger.standing(id)
    }

    /// Open the draft of the review `scope` names, or close the draft when no
    /// review is shown. Returns whether the open draft changed.
    pub(crate) fn follow(&mut self, scope: Option<ReviewScope>) -> bool {
        let same = match (&self.scope, &scope) {
            (Some(open), Some(wanted)) => open.same_review(wanted),
            (None, None) => true,
            _ => false,
        };
        if same {
            // The review moved to other revisions: the draft is the same one.
            self.scope = scope;
            return false;
        }
        self.notice = None;
        self.draft = scope.as_ref().map(|scope| match &self.store {
            Some(store) => store.load(&scope.source, &scope.review),
            None => ReviewDraft::new(scope.source.clone(), scope.review.clone()),
        });
        self.ledger.follow(
            scope
                .as_ref()
                .map(|scope| (scope.source.clone(), scope.review.clone())),
        );
        self.scope = scope;
        true
    }

    pub(crate) fn scope(&self) -> Option<&ReviewScope> {
        self.scope.as_ref()
    }

    pub(crate) fn draft(&self) -> Option<&ReviewDraft> {
        self.draft.as_ref()
    }

    pub(crate) fn panel_open(&self) -> bool {
        self.panel_open
    }

    pub(crate) fn toggle_panel(&mut self) {
        self.panel_open = !self.panel_open;
    }

    /// Show the panel, whatever it was.
    pub(crate) fn show_panel(&mut self) {
        self.panel_open = true;
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(crate) fn say(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    pub(crate) fn clear_notice(&mut self) {
        self.notice = None;
    }

    /// Write a new finding and keep the draft.
    pub(crate) fn add(
        &mut self,
        text: &str,
        against: ComparisonContext,
        target: FindingTarget,
    ) -> Result<FindingId, DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        let id = draft.add(text, against, target)?;
        self.keep();
        Ok(id)
    }

    /// Replace a finding's words and keep the draft.
    pub(crate) fn edit(&mut self, id: &FindingId, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.edit(id, text)?;
        self.keep();
        Ok(())
    }

    /// Remove a finding and keep the draft.
    pub(crate) fn remove(&mut self, id: &FindingId) -> Option<Finding> {
        let removed = self.draft.as_mut()?.remove(id)?;
        self.keep();
        Some(removed)
    }

    /// Choose or release a finding for the forge, and keep the draft.
    pub(crate) fn select(&mut self, id: &FindingId, chosen: bool) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.select(Destination::Forge, id, chosen)?;
        self.keep();
        Ok(())
    }

    /// Choose or release a finding for the agent handoff, and keep the draft.
    ///
    /// This is a separate selection from the forge's: neither changes the
    /// other, and choosing a finding for a handoff publishes nothing.
    pub(crate) fn select_for_handoff(
        &mut self,
        id: &FindingId,
        chosen: bool,
    ) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.select(Destination::Handoff, id, chosen)?;
        self.keep();
        Ok(())
    }

    /// Keep the outcome the reviewer asks of a handoff, and keep the draft.
    pub(crate) fn set_outcome(&mut self, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.set_summary(Destination::Handoff, text)?;
        self.keep();
        Ok(())
    }

    /// Release the findings that were sent, and keep the draft. The findings
    /// themselves are not changed.
    pub(crate) fn release(&mut self, ids: &[FindingId]) {
        if let Some(draft) = self.draft.as_mut() {
            draft.release(Destination::Forge, ids);
            self.keep();
        }
    }

    /// Keep the summary being written for the forge, and keep the draft.
    pub(crate) fn set_summary(&mut self, text: &str) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.set_summary(Destination::Forge, text)?;
        self.keep();
        Ok(())
    }

    /// The number of the next plugin run of the open review, kept so it is never
    /// handed out twice.
    pub(crate) fn take_run_number(&mut self) -> Option<u64> {
        let number = self.draft.as_mut()?.take_run_number();
        self.keep();
        Some(number)
    }

    /// Add the findings a plugin's run contributed, each attributed to it and
    /// selected for nothing, and keep the draft once.
    ///
    /// A finding whose key the plugin has already contributed to this review is
    /// left as it is, even if the reviewer has since changed or removed it.
    pub(crate) fn contribute(
        &mut self,
        items: &[proofread_extensions::ContributedFinding],
        against: &ComparisonContext,
        who: &Contributor,
    ) -> Contributed {
        let mut tally = Contributed::default();
        let Some(draft) = self.draft.as_mut() else {
            return tally;
        };
        for item in items {
            if draft.has_contribution(&who.plugin, &item.key) {
                tally.kept += 1;
                continue;
            }
            let origin = FindingOrigin::new(
                who.plugin.clone(),
                who.title.clone(),
                who.run,
                item.key.clone(),
                who.at,
            );
            match draft.add_contributed(
                item.text.clone(),
                against.clone(),
                item.target.clone(),
                origin,
            ) {
                Ok(_) => tally.added += 1,
                Err(DraftError::Full) => tally.full += 1,
                Err(_) => tally.refused += 1,
            }
        }
        if tally.added > 0 {
            self.keep();
        }
        tally
    }

    /// Keep what a run did in the draft of the review `scope` names, which need
    /// not be the one open: a run that ended after the reviewer moved on is
    /// still recorded in the review it ran for.
    pub(crate) fn record_run_in(&mut self, scope: &ReviewScope, record: RunRecord) {
        let open = self
            .scope
            .as_ref()
            .is_some_and(|open| open.same_review(scope));
        if open && let Some(draft) = self.draft.as_mut() {
            draft.record_run(record);
            self.keep();
            return;
        }
        if let Some(store) = &self.store {
            let mut draft = store.load(&scope.source, &scope.review);
            draft.record_run(record);
            let _ = store.save(&draft);
        }
    }

    /// Carry every finding to the comparison an update moved the review to, and
    /// keep the draft. No finding is removed or reworded.
    pub(crate) fn carry_forward(
        &mut self,
        comparison: &Comparison,
        against: &ComparisonContext,
    ) -> Option<CarryReport> {
        let report = self.draft.as_mut()?.carry_forward(comparison, against);
        self.keep();
        Some(report)
    }

    /// Keep an unmatched finding as it is, and keep the draft.
    pub(crate) fn keep_unmatched(&mut self, id: &FindingId) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.keep_unmatched(id)?;
        self.keep();
        Ok(())
    }

    /// Place an unmatched finding on a line the reviewer chose, and keep the
    /// draft.
    pub(crate) fn place_on_line(
        &mut self,
        id: &FindingId,
        comparison: &Comparison,
        against: &ComparisonContext,
        file: &FileId,
        side: Side,
        line: usize,
    ) -> Result<(), DraftError> {
        let draft = self.draft.as_mut().ok_or(DraftError::Missing)?;
        draft.place_on_line(id, comparison, against, file, side, line)?;
        self.keep();
        Ok(())
    }

    /// Save the draft to this device.
    ///
    /// A save that fails is said out loud, because the reviewer would
    /// otherwise believe their words were safe; the draft stays in memory and
    /// the next change tries again. The write is small and atomic, so it is
    /// done before the change is reported: an interrupted session never loses
    /// a finding the reviewer saw saved.
    fn keep(&mut self) {
        let (Some(store), Some(draft)) = (&self.store, &self.draft) else {
            return;
        };
        self.notice = store.save(draft).err().map(|_| {
            "This draft could not be saved on this device. It is kept for this session.".to_owned()
        });
    }
}

/// Where a finding is, in words: the same phrase the card, the draft list and
/// the editor use. After an update it says where the finding is in the review
/// now, or what it was written on when that place could not be found.
pub(crate) fn place(finding: &Finding) -> String {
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
pub(crate) fn update_note(finding: &Finding) -> Option<String> {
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
/// review stands on now.
pub(crate) fn written_on_note(finding: &Finding) -> Option<String> {
    let carried = finding.carried()?;
    let was = finding.written_against();
    let now = carried.against();
    if was.base_revision() == now.base_revision() && was.head_revision() == now.head_revision() {
        return None;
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

/// What a finding was written against, in words: the pinned revisions, and for
/// a line the text it said then. It is what a later update compares with.
pub(crate) fn written_against(finding: &Finding) -> String {
    let against = finding.written_against();
    let short = |revision: &str| revision.chars().take(7).collect::<String>();
    let mut text = format!(
        "Written against {} → {}",
        short(against.base_revision()),
        short(against.head_revision())
    );
    if let FindingTarget::Line(_, line) = finding.target() {
        text.push_str(&format!(" · the line said: {}", line.text()));
    }
    text
}

/// A side's name for a reader.
pub(crate) fn side_word(side: Side) -> &'static str {
    match side {
        Side::Original => "original",
        Side::Modified => "modified",
    }
}

/// The count of findings about one file, said as a phrase for a row's name.
pub(crate) fn count_phrase(count: usize) -> String {
    match count {
        1 => "1 private finding".to_owned(),
        count => format!("{count} private findings"),
    }
}

/// Who contributed a finding, when a plugin did: its name as it was then and
/// the run, in words. Never the reviewer's own finding, so the two cannot be
/// mistaken for each other by colour or position.
pub(crate) fn attribution(finding: &Finding) -> Option<String> {
    let origin = finding.origin()?;
    Some(format!(
        "From {} (plugin) · run {}",
        origin.title(),
        origin.run()
    ))
}

/// What the reviewer did to a contributed finding since it arrived, when they
/// changed its words. Its attribution is kept.
pub(crate) fn edited_note(finding: &Finding) -> Option<String> {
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

/// What a card's buttons ask for, by finding.
pub(crate) type FindingHandler = Rc<dyn Fn(&FindingId, &mut Window, &mut App)>;

/// What each button of a finding's card does.
#[derive(Clone)]
pub(crate) struct CardHandlers {
    pub(crate) edit: FindingHandler,
    pub(crate) remove: FindingHandler,
    /// Place an unmatched line finding on the line selected in the diff.
    pub(crate) place: FindingHandler,
    /// Keep an unmatched finding as it is.
    pub(crate) keep: FindingHandler,
    /// What the history says about each finding.
    pub(crate) marks: Marks,
}

/// One finding as a card: the note that it is private, where it is, the
/// reviewer's words, and the things to do with it.
///
/// `scope` keeps the element identities of one place's cards distinct from
/// another's: the same finding is shown in the diff and in the draft list.
pub(crate) fn card(
    scope: &'static str,
    finding: &Finding,
    handlers: &CardHandlers,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let mut label = match finding.origin() {
        Some(origin) => format!(
            "Finding from {} (plugin, run {}) on {}: {}",
            origin.title(),
            origin.run(),
            place(finding),
            finding.text()
        ),
        None => format!("Private finding on {}: {}", place(finding), finding.text()),
    };
    let mark = handlers
        .marks
        .get(finding.id())
        .cloned()
        .unwrap_or_else(|| Mark {
            phrase: "never sent".to_owned(),
            notes: Vec::new(),
        });
    let notes: Vec<String> = [
        edited_note(finding),
        update_note(finding),
        written_on_note(finding),
    ]
    .into_iter()
    .flatten()
    .chain(mark.notes.iter().cloned())
    .collect();
    for note in &notes {
        label.push_str(&format!(". {note}"));
    }
    let unmatched = finding.is_unmatched();
    let can_place = unmatched
        && matches!(finding.target(), FindingTarget::Line(..))
        && !finding.is_kept_unmatched();
    let can_keep = unmatched && !finding.is_kept_unmatched();
    let (edit, remove, place_here, keep) = (
        handlers.edit.clone(),
        handlers.remove.clone(),
        handlers.place.clone(),
        handlers.keep.clone(),
    );
    let ids = (
        finding.id().clone(),
        finding.id().clone(),
        finding.id().clone(),
        finding.id().clone(),
    );
    let button = |kind: &str, label: &'static str, name: &'static str| {
        Button::new(ElementId::Name(
            format!("proofread-{scope}-{kind}/{}", finding.id().as_str()).into(),
        ))
        .xsmall()
        .ghost()
        .label(label)
        .accessibility_label(name)
    };
    div()
        .id(ElementId::Name(
            format!("proofread-{scope}/{}", finding.id().as_str()).into(),
        ))
        .role(Role::Group)
        .test_support()
        .aria_label(label)
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .mx_2()
        .my_1()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(if unmatched {
            theme.warning
        } else {
            theme.border
        })
        .bg(theme.muted)
        .text_color(theme.foreground)
        .text_sm()
        .child(div().text_xs().text_color(theme.muted_foreground).child(
            match attribution(finding) {
                Some(from) => format!(
                    "{from} · private · on this device only · {} · {}",
                    mark.phrase,
                    place(finding)
                ),
                None => format!("{PRIVATE_BASE} · {} · {}", mark.phrase, place(finding)),
            },
        ))
        .children(notes.into_iter().enumerate().map(|(index, note)| {
            div()
                .id(ElementId::Name(
                    format!("proofread-{scope}-note{index}/{}", finding.id().as_str()).into(),
                ))
                .role(Role::Label)
                .test_support()
                .aria_label(note.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(note)
        }))
        .child(div().min_w_0().child(finding.text().to_owned()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    button("edit", "Edit", "Edit this private finding")
                        .on_click(move |_: &ClickEvent, window, cx| edit(&ids.0, window, cx)),
                )
                .child(
                    button("remove", "Remove", "Remove this private finding")
                        .on_click(move |_: &ClickEvent, window, cx| remove(&ids.1, window, cx)),
                )
                .when(can_place, |this| {
                    this.child(
                        button(
                            "place",
                            "Place on selected line",
                            "Place this private finding on the line selected in the diff",
                        )
                        .on_click(move |_: &ClickEvent, window, cx| place_here(&ids.2, window, cx)),
                    )
                })
                .when(can_keep, |this| {
                    this.child(
                        button(
                            "keep",
                            "Keep as it is",
                            "Keep this private finding as it is, not placed on any line",
                        )
                        .on_click(move |_: &ClickEvent, window, cx| keep(&ids.3, window, cx)),
                    )
                }),
        )
        .into_any_element()
}

/// How many of `findings` are about `file`.
pub(crate) fn count_in_file(findings: &[Finding], file: &FileId) -> usize {
    findings
        .iter()
        .filter(|finding| {
            finding
                .shown_file()
                .is_some_and(|context| context.file() == file)
        })
        .count()
}
