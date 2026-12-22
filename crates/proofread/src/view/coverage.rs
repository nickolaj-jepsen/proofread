use proofread_coverage::{ChangeIdentity, CoverageError, CoverageMode, CoverageSource};
use proofread_review::FileId;

use proofread_review_id::branch_draft_key;

use super::*;
use crate::scope::ReviewScope;
use proofread_ui_reader::coverage::FileMark;

impl Proofread {
    #[cfg(test)]
    pub(super) fn coverage_is_stale(&self, cx: &App) -> bool {
        self.review.coverage.scope() != self.coverage_scope(cx).as_ref()
            || self.review.coverage.comparison()
                != self.covered_comparison(cx).as_ref().map(|c| c.id())
    }

    #[cfg(test)]
    fn covered_comparison(&self, cx: &App) -> Option<proofread_review::Comparison> {
        self.shown_scope(cx)?;
        self.detail.read(cx).comparison().cloned()
    }

    /// The review whose marks are shown. Some of a review's commits have the
    /// marks of the review of those commits alone: a file marked in one commit
    /// is not read in the others.
    fn coverage_scope(&self, cx: &App) -> Option<ReviewScope> {
        let scope = self.review_scope(cx)?;
        let part = self
            .review
            .branch
            .as_ref()
            .filter(|branch| branch.part_and_whole().is_some())
            .and_then(|branch| branch.commits());
        let Some(commits) = part else {
            return Some(scope);
        };
        let repository = self.local.read(cx).summary()?.id().as_str();
        Some(ReviewScope {
            key: branch_draft_key(repository, &commits.base, &commits.newest),
            base_revision: commits.base.clone(),
            head_revision: commits.newest.clone(),
        })
    }

    pub(super) fn sync_coverage(&mut self, cx: &mut Context<Self>) {
        let own = self.review_scope(cx);
        let scope = self.coverage_scope(cx);
        let part = scope.as_ref().map(|scope| scope.key.clone());
        self.review.coverage.follow(scope);
        let shown = self.shown_scope(cx).is_some();
        let comparison = self.detail.read(cx).comparison();
        self.review.coverage.learn(comparison.filter(|_| shown));
        let whole = self
            .review
            .branch
            .as_ref()
            .and_then(|branch| branch.part_and_whole())
            .map(|(_, whole)| whole.comparison());
        self.review
            .coverage
            .within(own.as_ref().map(|own| &own.key).zip(whole));
        if whole.is_some() {
            self.review.part_key = part;
        }
        self.push_coverage(cx);
    }

    /// The branch review's own key, also while it is being read.
    fn own_key(&self, cx: &App) -> Option<ReviewKey> {
        let request = self.review.branch.as_ref()?.request();
        let repository = self.local.read(cx).summary()?.id().as_str();
        Some(branch_draft_key(
            repository,
            request.base().name(),
            request.head().name(),
        ))
    }

    fn push_coverage(&mut self, cx: &mut Context<Self>) {
        let view = self.review.coverage.view();
        self.detail
            .update(cx, |detail, cx| detail.set_coverage(view, cx));
        self.keep_review_record(cx);
        cx.notify();
    }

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
        // The commits left are not on screen any more, so what they share with
        // the whole review is marked there by its name.
        let whole = self
            .review
            .branch
            .as_ref()
            .filter(|branch| {
                self.review.part_key.as_ref() == Some(review) && branch.part_and_whole().is_none()
            })
            .and_then(|branch| branch.own_comparison())
            .and_then(|own| own.comparison().file(file))
            .is_some_and(|own| change.covers(&ChangeIdentity::of(own)))
            .then(|| self.own_key(cx))
            .flatten();
        let mut marked = false;
        for review in whole.as_ref().into_iter().chain([review]) {
            marked |= self.review.coverage.mark_in(
                review,
                file,
                change.clone(),
                CoverageSource::Automatic,
            );
        }
        if marked {
            self.push_coverage(cx);
        }
    }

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

    pub(super) fn mark_files(&mut self, ids: &[FileId], reviewed: bool, cx: &mut Context<Self>) {
        self.sync_coverage(cx);
        if !self.review.coverage.is_active() {
            return;
        }
        let automatic = self.review.coverage.mode() == CoverageMode::Automatic;
        let selected = self.detail.read(cx).selected_file_id();
        let unmarked = if reviewed {
            self.review
                .coverage
                .mark_many(ids, &CoverageSource::Reviewer);
            Vec::new()
        } else {
            self.review.coverage.unmark_many(ids)
        };
        if automatic && selected.is_some_and(|selected| unmarked.contains(&selected)) {
            self.detail
                .update(cx, |detail, cx| detail.note_unmarked(cx));
        }
        self.push_coverage(cx);
    }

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
