//! Finding cards in the diff: which finding hangs where, how many a file has,
//! and what moving the keyboard into a card does.
//!
//! A line finding is drawn under its line and a file finding under its file's
//! header, both as the diff's own annotations, which the diff re-reads every
//! frame: adding, changing or removing a card never hands the diff its files
//! again. A finding on the whole change is the pinned strip's, not the diff's.

use super::*;
use proofread_ui_findings::finding_card::{self, Frame};

/// What a finding's card focus handle is called in [`ReviewDetail::card_focus`],
/// which thread cards share.
fn focus_key(id: &FindingId) -> String {
    format!("finding/{}", id.as_str())
}

/// The path of the file a finding is about as a file (not a line), when the
/// file is in the review.
fn file_level_path(finding: &Finding) -> Option<&str> {
    match finding.shown() {
        Shown::File(file) | Shown::Unmatched(Some(file)) => Some(file.path()),
        _ => None,
    }
}

/// The focus handle of a finding's card in the diff, made on first use. When the
/// keyboard moves into the card the diff scrolls to the card, so a control on
/// it is never left below the fold.
pub(super) fn finding_focus(
    detail: &Entity<ReviewDetail>,
    id: &FindingId,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::FocusHandle {
    detail.update(cx, |this, cx| {
        let key = focus_key(id);
        if let Some((handle, _)) = this.card_focus.get(&key) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        let finding = id.clone();
        let subscription = cx.on_focus_in(&handle, window, move |this, _, cx| {
            this.bring_finding_into_view(&finding, cx);
        });
        this.card_focus.insert(key, (handle.clone(), subscription));
        handle
    })
}

impl ReviewDetail {
    /// The findings drawn under a line.
    pub(super) fn line_findings(&self) -> Vec<Finding> {
        self.findings
            .iter()
            .flatten()
            .filter(|finding| matches!(finding.shown(), Shown::Line(..)))
            .cloned()
            .collect()
    }

    /// The findings drawn under the header of the file at `path`, which are
    /// about the file and not a line of it: an unmatched finding whose file is
    /// still in the review is one of them.
    pub(super) fn file_findings_at(&self, path: &str) -> Vec<Finding> {
        self.findings
            .iter()
            .flatten()
            .filter(|finding| file_level_path(finding) == Some(path))
            .cloned()
            .collect()
    }

    /// Whether the file's own cards are drawn in the notice that stands in for a
    /// diff (a file with no text, read alone) and so must not be in the diff too.
    pub(super) fn cards_are_in_the_notice(&self, path: &str) -> bool {
        self.selected_no_text_summary().is_some()
            && self.selected_file_path().as_deref() == Some(path)
    }

    /// The annotations a line finding and a file finding make in the diff.
    ///
    /// A collapsed file shows its header and nothing under it; the header says
    /// how many findings it holds.
    pub(super) fn finding_annotations(&self) -> Vec<DiffAnnotation> {
        let mut annotations: Vec<DiffAnnotation> = self
            .line_findings()
            .iter()
            .filter_map(|finding| match finding.shown() {
                Shown::Line(file, line) => Some(DiffAnnotation::line(
                    finding_card::card_id(finding.id()),
                    DiffLinePosition::new(
                        file.path().to_owned(),
                        diff_side(line.side()),
                        line.line(),
                    ),
                )),
                _ => None,
            })
            .collect();
        annotations.extend(self.findings.iter().flatten().filter_map(|finding| {
            let path = file_level_path(finding)?;
            (!self.scroll.is_collapsed(path) && !self.cards_are_in_the_notice(path))
                .then(|| DiffAnnotation::file(finding_card::card_id(finding.id()), path))
        }));
        annotations
    }

    /// How many findings the file at `path` holds, on its lines and on the file.
    pub(super) fn findings_in(&self, path: &str) -> usize {
        self.findings
            .iter()
            .flatten()
            .filter(|finding| match finding.shown() {
                Shown::Line(file, _) => file.path() == path,
                _ => file_level_path(finding) == Some(path),
            })
            .count()
    }

    /// The cards of the selected file that stand in a notice's place, with the
    /// notice, when the diff is covered by it.
    pub(super) fn notice_cards(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let path = self.selected_file_path()?;
        if !self.cards_are_in_the_notice(&path) {
            return None;
        }
        let here = self.file_findings_at(&path);
        if here.is_empty() {
            return None;
        }
        let handlers = card_handlers(
            &cx.entity(),
            self.owner.clone(),
            self.stands.clone(),
            self.actions.clone(),
        );
        Some(
            div()
                .id("proofread-file-findings")
                .role(Role::Group)
                .test_support()
                .aria_label("Findings on this file")
                .flex()
                .flex_col()
                .children(
                    here.iter()
                        .map(|finding| finding_card::render(finding, Frame::Pinned, &handlers, cx)),
                )
                .into_any_element(),
        )
    }

    /// Scroll the diff so the card of a finding is where it can be read.
    pub(super) fn bring_finding_into_view(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        let Some(finding) = self
            .findings
            .iter()
            .flatten()
            .find(|finding| finding.id() == id)
            .cloned()
        else {
            return;
        };
        match finding.shown() {
            Shown::Line(file, line) => {
                let position = DiffLinePosition::new(
                    file.path().to_owned(),
                    diff_side(line.side()),
                    line.line(),
                );
                self.scroll.bring_line_to_top(position, cx);
            }
            _ => {
                if let Some(path) = file_level_path(&finding) {
                    self.scroll.bring_file_to_top(path, cx);
                }
            }
        }
    }

    /// The findings drawn under the line the reviewer has selected.
    pub fn findings_at_selected_line(&self, cx: &App) -> Vec<Finding> {
        let Some(pick) = self.selected_line(cx) else {
            return Vec::new();
        };
        self.line_findings()
            .into_iter()
            .filter(|finding| match finding.shown() {
                Shown::Line(file, line) => {
                    file.path() == pick.path && line.side() == pick.side && line.line() == pick.line
                }
                _ => false,
            })
            .collect()
    }
}
