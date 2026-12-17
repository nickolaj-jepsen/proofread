use proofread_git::HistoryEntry;
use proofread_review::{Comparison, ComparisonId, ReviewMetadata, ReviewSet};
use proofread_sample::SampleReview;
use proofread_ui_repositories::history::{ComparisonRow, ReviewHeader, ReviewSection};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ActiveSource {
    Sample,
    Forge { provider: String },
    Local,
}

pub(crate) fn sample_sections(review: &SampleReview) -> Vec<ReviewSection> {
    let rows = review
        .commits()
        .iter()
        .map(|commit| {
            let metadata = commit.metadata();
            ComparisonRow::new(
                commit.comparison().id().clone(),
                format!("{} · {}", metadata.short_id(), metadata.subject()),
                metadata.subject().to_owned(),
                format!("{} · {}", metadata.short_id(), metadata.author()),
            )
        })
        .collect();
    vec![ReviewSection::new("sample".to_owned(), None, rows)]
}

pub(crate) fn forge_sections(reviews: &ReviewSet) -> Vec<ReviewSection> {
    reviews
        .reviews()
        .iter()
        .map(|review| {
            let metadata = review.metadata();
            ReviewSection::new(
                metadata.id().as_str().to_owned(),
                Some(ReviewHeader::new(
                    metadata.id().as_str().to_owned(),
                    metadata.title().to_owned(),
                    metadata.context().to_owned(),
                )),
                review.comparisons().iter().map(comparison_row).collect(),
            )
        })
        .collect()
}

pub(crate) fn local_order(entries: &[HistoryEntry]) -> Vec<ComparisonId> {
    entries.iter().map(HistoryEntry::comparison_id).collect()
}

fn comparison_row(comparison: &Comparison) -> ComparisonRow {
    let target = format!(
        "{} → {}",
        comparison.original().label(),
        comparison.modified().label()
    );
    let files = comparison.files().len();
    ComparisonRow::new(
        comparison.id().clone(),
        target.clone(),
        target,
        if files == 1 {
            "1 changed file".to_owned()
        } else {
            format!("{files} changed files")
        },
    )
}

pub(crate) fn comparison_ids(sections: &[ReviewSection]) -> Vec<ComparisonId> {
    sections
        .iter()
        .flat_map(ReviewSection::rows)
        .map(|row| row.id().clone())
        .collect()
}

pub(crate) fn review_of<'a>(
    reviews: &'a ReviewSet,
    id: &ComparisonId,
) -> Option<(&'a ReviewMetadata, &'a Comparison)> {
    reviews
        .review_of(id)
        .map(|(review, comparison)| (review.metadata(), comparison))
}
