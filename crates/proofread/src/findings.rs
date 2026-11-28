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
    Window, div,
};
use proofread_review::{
    ComparisonContext, DraftError, FileId, Finding, FindingId, FindingTarget, ReviewDraft,
    ReviewId, ReviewSourceId, Side,
};

use crate::drafts::DraftStore;

/// The words that say, wherever a finding is written or read, that it is the
/// reviewer's own and goes nowhere.
pub(crate) const PRIVATE_NOTE: &str = "Private finding · on this device only, not sent";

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
    fn same_review(&self, other: &Self) -> bool {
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
}

impl Findings {
    pub(crate) fn with_store(store: Option<DraftStore>) -> Self {
        Self {
            store,
            ..Self::default()
        }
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
/// the editor use.
pub(crate) fn place(finding: &Finding) -> String {
    match finding.target() {
        FindingTarget::Comparison => "the whole comparison".to_owned(),
        FindingTarget::File(file) => format!("file {}", file.path()),
        FindingTarget::Line(file, line) => format!(
            "line {} of {} ({} side)",
            line.line(),
            file.path(),
            side_word(line.side())
        ),
        _ => "an unknown place".to_owned(),
    }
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

/// What a card's buttons ask for, by finding.
pub(crate) type FindingHandler = Rc<dyn Fn(&FindingId, &mut Window, &mut App)>;

/// One finding as a card: the note that it is private, where it is, the
/// reviewer's words, and the two things to do with it.
///
/// `scope` keeps the element identities of one place's cards distinct from
/// another's: the same finding is shown in the diff and in the draft list.
pub(crate) fn card(
    scope: &'static str,
    finding: &Finding,
    on_edit: FindingHandler,
    on_remove: FindingHandler,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let label = format!("Private finding on {}: {}", place(finding), finding.text());
    let edit_id = finding.id().clone();
    let remove_id = finding.id().clone();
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
        .border_color(theme.border)
        .bg(theme.muted)
        .text_color(theme.foreground)
        .text_sm()
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{PRIVATE_NOTE} · {}", place(finding))),
        )
        .child(div().min_w_0().child(finding.text().to_owned()))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new(ElementId::Name(
                        format!("proofread-{scope}-edit/{}", finding.id().as_str()).into(),
                    ))
                    .xsmall()
                    .ghost()
                    .label("Edit")
                    .accessibility_label("Edit this private finding")
                    .on_click(move |_: &ClickEvent, window, cx| on_edit(&edit_id, window, cx)),
                )
                .child(
                    Button::new(ElementId::Name(
                        format!("proofread-{scope}-remove/{}", finding.id().as_str()).into(),
                    ))
                    .xsmall()
                    .ghost()
                    .label("Remove")
                    .accessibility_label("Remove this private finding")
                    .on_click(move |_: &ClickEvent, window, cx| on_remove(&remove_id, window, cx)),
                ),
        )
        .into_any_element()
}

/// How many of `findings` are about `file`.
pub(crate) fn count_in_file(findings: &[Finding], file: &FileId) -> usize {
    findings
        .iter()
        .filter(|finding| {
            finding
                .target()
                .file_context()
                .is_some_and(|context| context.file() == file)
        })
        .count()
}
