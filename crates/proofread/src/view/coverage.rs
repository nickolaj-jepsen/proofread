//! Marking files reviewed in the workspace.
//!
//! Coverage is the reviewer's own record of progress through a review. Only the
//! commands here change it: choosing a file, reading it, stepping through its
//! changes, writing a finding and opening the draft are not coverage
//! operations. Every command is a change to local state and nothing else; no
//! request is made and nothing is sent to a forge.

use proofread_coverage::{ChangeIdentity, CoverageError, CoverageMode, CoverageSource};
use proofread_review::FileId;

use super::*;
use proofread_ui_reader::coverage::FileMark;

impl Proofread {
    /// Whether what coverage knows is not what the screen shows: another
    /// review, or another comparison of it.
    ///
    /// The window no longer asks this to repair a frame: it is kept for the
    /// tests that hold the handover to account at the events that change it.
    #[cfg(test)]
    pub(super) fn coverage_is_stale(&self, cx: &App) -> bool {
        self.review.coverage.scope() != self.review_scope(cx).as_ref()
            || self.review.coverage.comparison()
                != self.covered_comparison(cx).as_ref().map(|c| c.id())
    }

    /// The comparison whose files coverage is about: the one on screen, when it
    /// is a review's. A review being brought back has none yet.
    #[cfg(test)]
    fn covered_comparison(&self, cx: &App) -> Option<proofread_review::Comparison> {
        self.shown_scope(cx)?;
        self.detail.read(cx).comparison().cloned()
    }

    /// Open the marks of the review on screen and hand them to the detail
    /// region. Cheap when nothing changed.
    pub(super) fn sync_coverage(&mut self, cx: &mut Context<Self>) {
        let scope = self.review_scope(cx);
        self.review.coverage.follow(scope);
        // Only a review that is shown has files to cover; one being brought
        // back keeps its marks on disk until it is.
        let shown = self.shown_scope(cx).is_some();
        // The comparison is borrowed for this one step: learning names its
        // files and copies their identities, and it copies nothing at all when
        // the comparison is already the one coverage follows. Every mark would
        // otherwise copy the diff's files here.
        let comparison = self.detail.read(cx).comparison();
        self.review.coverage.learn(comparison.filter(|_| shown));
        self.push_coverage(cx);
    }

    fn push_coverage(&mut self, cx: &mut Context<Self>) {
        let view = self.review.coverage.view();
        self.detail
            .update(cx, |detail, cx| detail.set_coverage(view, cx));
        self.keep_review_record(cx);
        cx.notify();
    }

    /// The reviewer moved off a file whose end the automatic rule saw: mark it,
    /// for the change that was on screen, unless it is already reviewed.
    ///
    /// Made at the moment of leaving and only while Automatic is still the
    /// mode, in the review the file was left in.
    pub(super) fn mark_left_file(
        &mut self,
        review: &proofread_review::ReviewKey,
        file: &FileId,
        change: ChangeIdentity,
        cx: &mut Context<Self>,
    ) {
        if self.review.coverage.mode() != CoverageMode::Automatic {
            return;
        }
        if self
            .review
            .coverage
            .mark_in(review, file, change, CoverageSource::Automatic)
        {
            self.push_coverage(cx);
        }
    }

    /// Mark the selected file reviewed and go to the next file that is not.
    ///
    /// The next file is the next one after this in the list that is not already
    /// reviewed. The list is never wrapped: at the end the reviewer stays on
    /// the file and is told so, and told how many earlier files are still not
    /// reviewed. A file that is already reviewed gets no second mark; the
    /// command still moves on.
    pub(super) fn mark_reviewed_and_next(&mut self, cx: &mut Context<Self>) {
        self.sync_coverage(cx);
        if !self.review.coverage.is_active() {
            return;
        }
        let (Some(file), Some(index)) = ({
            let detail = self.detail.read(cx);
            (detail.selected_file_id(), detail.selected_file_index())
        }) else {
            return;
        };
        let path = self
            .detail
            .read(cx)
            .selected_file_path()
            .unwrap_or_default();
        let marked = match self.review.coverage.mark(&file, CoverageSource::Reviewer) {
            Ok(marked) => marked,
            Err(CoverageError::Off) => return,
            Err(_) => {
                self.review.coverage.say_about(
                    file,
                    "This review holds as many marks as it can; unmark a file first.",
                );
                self.push_coverage(cx);
                return;
            }
        };
        if !matches!(
            self.review.coverage.mark_of(&file),
            Some(FileMark::Reviewed { .. })
        ) {
            // The mark could not be made or kept; the notice says why, and the
            // reviewer stays where they are.
            self.push_coverage(cx);
            return;
        }
        // The file collapses before the reviewer is taken on, so the next file
        // is brought to the top of the scroll as it now stands.
        self.push_coverage(cx);
        let (ids, paths): (Vec<FileId>, Vec<String>) = self
            .detail
            .read(cx)
            .file_entries()
            .iter()
            .map(|entry| (entry.id().clone(), entry.path().to_owned()))
            .unzip();
        let is_reviewed = |coverage: &crate::coverage::Coverage, id: &FileId| {
            matches!(coverage.mark_of(id), Some(FileMark::Reviewed { .. }))
        };
        // With a file filter on, `r` stays inside the files that are listed and
        // says when not reviewed files are hidden: it never silently leaves the
        // filter or skips what the reviewer cannot see.
        let listed: Vec<bool> = {
            let detail = self.detail.read(cx);
            ids.iter().map(|id| detail.lists_file(id)).collect()
        };
        let next = (index + 1..ids.len())
            .find(|at| listed[*at] && !is_reviewed(&self.review.coverage, &ids[*at]));
        let earlier = (0..index.min(ids.len()))
            .filter(|at| listed[*at] && !is_reviewed(&self.review.coverage, &ids[*at]))
            .map(|at| &ids[at])
            .collect::<Vec<_>>();
        let hidden_unreviewed = (0..ids.len())
            .filter(|at| !listed[*at] && !is_reviewed(&self.review.coverage, &ids[*at]))
            .count();
        let lead = if marked {
            format!("Marked {path} reviewed.")
        } else {
            format!("{path} was already reviewed.")
        };
        let target = match next {
            Some(at) => {
                let id = ids[at].clone();
                self.detail.update(cx, |detail, cx| {
                    detail.select_file(&id, cx);
                });
                let text = format!("{lead} Now on {}.", paths[at]);
                self.review.coverage.say_about(id, text);
                self.push_coverage(cx);
                return;
            }
            None => file.clone(),
        };
        let hidden_note = crate::filters::hidden_unreviewed_phrase(hidden_unreviewed);
        let text = match earlier.len() {
            0 if hidden_unreviewed > 0 => {
                format!("{lead} No listed file follows that is not reviewed.{hidden_note}")
            }
            0 => "All files reviewed.".to_owned(),
            1 => format!("1 earlier file is still unreviewed.{hidden_note}"),
            count => format!("{count} earlier files are still unreviewed.{hidden_note}"),
        };
        self.review
            .coverage
            .say_at_end(target, text, earlier.first().copied().cloned());
        self.push_coverage(cx);
    }

    /// Mark files reviewed, or remove their marks, from the file tree, without
    /// moving the reading position: a checkbox acts on its own row, or on every
    /// file of a folder.
    pub(super) fn mark_files(&mut self, ids: &[FileId], reviewed: bool, cx: &mut Context<Self>) {
        self.sync_coverage(cx);
        if !self.review.coverage.is_active() {
            return;
        }
        let automatic = self.review.coverage.mode() == CoverageMode::Automatic;
        let mut unmarked_selected = false;
        let selected = self.detail.read(cx).selected_file_id();
        for id in ids {
            if reviewed {
                if let Err(CoverageError::Off) =
                    self.review.coverage.mark(id, CoverageSource::Reviewer)
                {
                    return;
                }
            } else if matches!(self.review.coverage.unmark(id), Ok(true))
                && selected.as_ref() == Some(id)
            {
                unmarked_selected = true;
            }
        }
        if unmarked_selected && automatic {
            self.detail
                .update(cx, |detail, cx| detail.note_unmarked(cx));
        }
        self.push_coverage(cx);
    }

    /// Let analyzers mark `file` again, after the reviewer unreviewed it.
    pub(super) fn allow_analyzers(&mut self, file: &FileId, cx: &mut Context<Self>) {
        self.sync_coverage(cx);
        let path = self
            .detail
            .read(cx)
            .selected_file_path()
            .unwrap_or_default();
        if self.review.coverage.allow(file) {
            self.review.coverage.say_about(
                file.clone(),
                format!("Analyzers may mark {path} again; nothing was marked now."),
            );
        }
        self.push_coverage(cx);
    }

    /// Remove the mark of the selected file, without moving.
    pub(super) fn unmark_reviewed(&mut self, cx: &mut Context<Self>) {
        self.sync_coverage(cx);
        if !self.review.coverage.is_active() {
            return;
        }
        let Some(file) = self.detail.read(cx).selected_file_id() else {
            return;
        };
        let path = self
            .detail
            .read(cx)
            .selected_file_path()
            .unwrap_or_default();
        match self.review.coverage.unmark(&file) {
            Ok(true) => {
                if self.review.coverage.mode() == CoverageMode::Automatic {
                    self.detail
                        .update(cx, |detail, cx| detail.note_unmarked(cx));
                }
                self.review
                    .coverage
                    .say_about(file, format!("Unmarked {path}: it is not reviewed."));
            }
            Ok(false) => {}
            Err(_) => return,
        }
        self.push_coverage(cx);
    }
}
