use super::*;
use crate::revisions::{Applied, plan_update};
use proofread_review::ComparisonContext;
use proofread_ui_reader::detail::DetailPosition;
use proofread_ui_reader::presentation::ComparisonPresentation;

pub(super) struct RevisionRead {
    pub(super) earlier: Option<Comparison>,
    pub(super) comparison: Comparison,
    pub(super) roles: (&'static str, &'static str),
    pub(super) from: (String, String),
    pub(super) to: (String, String),
    pub(super) notes: Vec<String>,
    pub(super) show: ShowRead,
}

pub(super) enum ShowRead {
    Prepared(ComparisonPresentation),
    Staged,
    Scope(ComparisonId),
}

impl Proofread {
    /// `install` replaces the adapter's own review value — the branch's
    /// preparing review, or the forge's staged review — and is the one thing only the
    /// adapter knows. It runs after the common step has asked the review that
    /// was on screen where the reviewer was, which marks it held and which
    /// findings still stand, and before the reader, the projection and the
    /// record take the newer comparison: a file that left is counted in the
    /// review that still held it.
    pub(super) fn apply_revision_read(
        &mut self,
        read: RevisionRead,
        install: impl FnOnce(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        let RevisionRead {
            earlier,
            comparison,
            roles,
            from,
            to,
            notes: extra,
            show,
        } = read;
        let place = self.detail.read(cx).position();
        let plan = {
            let place = place
                .as_ref()
                .and_then(|place| Some((place.file()?, place.path()?, place.change())));
            plan_update(earlier.as_ref(), place, &comparison)
        };
        let covered_left = self.covered_files_leaving(&comparison, cx);
        let against = ComparisonContext::new(&comparison, to.0.clone(), to.1.clone());
        self.review
            .findings
            .carry_forward(&comparison, &against, self.is_forge_review());
        let mut notes = plan.notes.clone();
        notes.extend(crate::findings::released_words(
            self.review.findings.released_by_update(),
        ));
        notes.extend(extra);
        install(self, cx);
        self.review.revisions.updated(Applied {
            roles,
            from,
            to,
            changed: plan.changed.clone(),
            left: plan.left,
            covered_left,
            notes,
        });
        let landing = plan
            .landing
            .map(|(file, path, change)| DetailPosition::restored(Some(file), Some(path), change));
        let changed = plan.changed;
        let scoped = matches!(show, ShowRead::Scope(_));
        self.selected = Some(match &show {
            ShowRead::Scope(id) => id.clone(),
            ShowRead::Prepared(_) | ShowRead::Staged => comparison.id().clone(),
        });
        self.review.pending_update = None;
        self.detail.update(cx, |detail, cx| {
            match show {
                ShowRead::Scope(id) => {
                    detail.begin_comparison(&id, cx);
                }
                ShowRead::Prepared(presentation) => {
                    if let Some(landing) = landing {
                        detail.land_next_on(landing);
                    }
                    detail.carry_visit_into(&comparison);
                    detail.show_prepared(&comparison, presentation, cx);
                }
                ShowRead::Staged => {
                    if let Some(landing) = landing {
                        detail.land_next_on(landing);
                    }
                    detail.carry_visit_into(&comparison);
                    detail.show(&comparison, cx);
                }
            }
            detail.set_updated_paths(changed, cx);
        });
        if scoped {
            self.read_branch(cx);
        }
        self.project_destination(cx);
        self.note_review(cx);
        cx.notify();
    }
}
