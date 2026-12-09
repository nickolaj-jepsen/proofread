//! The workspace's active review source, as the history list displays it.
//!
//! One pane lists comparisons whether they came from the built-in sample or
//! from an extension's forge contribution. The source supplies only data and
//! short human labels; the elements, identities, and selection are the
//! workspace's own, so an extension cannot replace the review UI hierarchy.
//! The rows the pane draws are the history pane's own records; this module
//! builds them from each source.

use proofread_git::HistoryEntry;
use proofread_review::{Comparison, ComparisonId, ReviewMetadata, ReviewSet};
use proofread_sample::SampleReview;
pub(crate) use proofread_ui_repositories::history::{ComparisonRow, ReviewHeader, ReviewSection};

/// Which source the workspace is showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ActiveSource {
    /// The built-in deterministic sample review.
    Sample,
    /// A forge provider a loaded extension contributed.
    Forge { provider: String },
    /// The local repository the user opened.
    Local,
}

/// The built-in sample's commits, each row naming its own commit.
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

/// A forge source's reviews: one header per review, then its comparisons.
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

/// An opened repository's commits in display order.
///
/// Only identities are derived here: the graph rows build their own formatted
/// labels for the visible range, so a long history does not format every loaded
/// commit on each frame.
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

/// The selectable comparisons in display order.
pub(crate) fn comparison_ids(sections: &[ReviewSection]) -> Vec<ComparisonId> {
    sections
        .iter()
        .flat_map(ReviewSection::rows)
        .map(|row| row.id().clone())
        .collect()
}

/// The review metadata of one comparison in a forge review set.
pub(crate) fn review_of<'a>(
    reviews: &'a ReviewSet,
    id: &ComparisonId,
) -> Option<(&'a ReviewMetadata, &'a Comparison)> {
    reviews
        .review_of(id)
        .map(|(review, comparison)| (review.metadata(), comparison))
}
