use super::*;
use proofread_ui_findings::finding_card::{self, Frame};

fn focus_key(id: &FindingId) -> String {
    format!("finding/{}", id.as_str())
}

fn file_level_path(finding: &Finding) -> Option<&str> {
    match finding.shown() {
        Shown::File(file) | Shown::Unmatched(Some(file)) => Some(file.path()),
        _ => None,
    }
}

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
    pub(super) fn line_findings(&self) -> Vec<Finding> {
        self.findings
            .iter()
            .flatten()
            .filter(|finding| matches!(finding.shown(), Shown::Line(..)))
            .cloned()
            .collect()
    }

    pub(super) fn file_findings_at(&self, path: &str) -> Vec<Finding> {
        self.findings
            .iter()
            .flatten()
            .filter(|finding| file_level_path(finding) == Some(path))
            .cloned()
            .collect()
    }

    pub(super) fn cards_are_in_the_notice(&self, path: &str) -> bool {
        self.selected_no_text_summary().is_some()
            && self.selected_file_path().as_deref() == Some(path)
    }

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
                self.go_to_line(position, cx);
            }
            _ => {
                if let Some(path) = file_level_path(&finding) {
                    self.scroll.bring_file_to_top(path, cx);
                }
            }
        }
    }

    /// The findings whose card is under the selected line, or else those on a
    /// run that it is one of.
    pub fn findings_at_selected_line(&self, cx: &App) -> Vec<Finding> {
        let Some(pick) = self.selected_line(cx) else {
            return Vec::new();
        };
        let mut here = self.line_findings();
        here.retain(|finding| match finding.shown() {
            Shown::Line(file, line) => {
                file.path() == pick.path
                    && line.side() == pick.side
                    && line.first() <= pick.line
                    && pick.first <= line.line()
            }
            _ => false,
        });
        let under = |finding: &Finding| matches!(finding.shown(), Shown::Line(_, line) if line.line() == pick.line);
        if here.iter().any(under) {
            here.retain(under);
        }
        here
    }
}
