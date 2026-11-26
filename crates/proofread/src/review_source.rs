//! The workspace's active review source, as the history list displays it.
//!
//! One pane lists comparisons whether they came from the built-in sample or
//! from an extension's forge contribution. The source supplies only data and
//! short human labels; the elements, identities, and selection are the
//! workspace's own, so an extension cannot replace the review UI hierarchy.

use proofread_git::HistoryEntry;
use proofread_review::{Comparison, ComparisonId, ReviewMetadata, ReviewSet};
use proofread_sample::SampleReview;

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

/// One review's identity and context, as its header states them.
pub(crate) struct ReviewHeader {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) context: String,
}

/// One selectable comparison row.
pub(crate) struct ComparisonRow {
    pub(crate) id: ComparisonId,
    /// The row's accessible name.
    pub(crate) label: String,
    /// The row's first, prominent line.
    pub(crate) title: String,
    /// The row's second, muted line.
    pub(crate) secondary: String,
}

/// One review and its comparisons, in the order the source supplied them.
pub(crate) struct ReviewSection {
    /// A stable key for this review's elements.
    pub(crate) key: String,
    /// The review's identity and context; absent for the sample's commits,
    /// which the history already lists one row each.
    pub(crate) header: Option<ReviewHeader>,
    pub(crate) rows: Vec<ComparisonRow>,
}

/// The built-in sample's commits, each row naming its own commit.
pub(crate) fn sample_sections(review: &SampleReview) -> Vec<ReviewSection> {
    let rows = review
        .commits()
        .iter()
        .map(|commit| {
            let metadata = commit.metadata();
            ComparisonRow {
                id: commit.comparison().id().clone(),
                label: format!("{} · {}", metadata.short_id(), metadata.subject()),
                title: metadata.subject().to_owned(),
                secondary: format!("{} · {}", metadata.short_id(), metadata.author()),
            }
        })
        .collect();
    vec![ReviewSection {
        key: "sample".to_owned(),
        header: None,
        rows,
    }]
}

/// A forge source's reviews: one header per review, then its comparisons.
pub(crate) fn forge_sections(reviews: &ReviewSet) -> Vec<ReviewSection> {
    reviews
        .reviews()
        .iter()
        .map(|review| {
            let metadata = review.metadata();
            ReviewSection {
                key: metadata.id().as_str().to_owned(),
                header: Some(ReviewHeader {
                    id: metadata.id().as_str().to_owned(),
                    title: metadata.title().to_owned(),
                    context: metadata.context().to_owned(),
                }),
                rows: review.comparisons().iter().map(comparison_row).collect(),
            }
        })
        .collect()
}

/// An opened repository's commits, one row each, as the history read them.
///
/// The row's identity is derived from the commit's object id, so paging,
/// reordering, and re-rendering all keep the persistent selection on the same
/// commit.
///
/// The formatted labels are rebuilt from the loaded page on each frame. That is
/// bounded work at a page of [`proofread_git::HISTORY_PAGE_SIZE`] rows; a larger
/// history needs a virtualized list that formats only the visible rows.
pub(crate) fn local_sections(entries: &[HistoryEntry]) -> Vec<ReviewSection> {
    let rows = entries
        .iter()
        .map(|entry| ComparisonRow {
            id: entry.comparison_id(),
            label: format!("{} · {}", entry.short_oid(), entry.subject()),
            title: entry.subject().to_owned(),
            secondary: format!(
                "{} · {} · {}",
                entry.short_oid(),
                entry.author(),
                entry.authored_at()
            ),
        })
        .collect();
    vec![ReviewSection {
        key: "local".to_owned(),
        header: None,
        rows,
    }]
}

fn comparison_row(comparison: &Comparison) -> ComparisonRow {
    let target = format!(
        "{} → {}",
        comparison.original().label(),
        comparison.modified().label()
    );
    let files = comparison.files().len();
    ComparisonRow {
        id: comparison.id().clone(),
        label: target.clone(),
        title: target,
        secondary: if files == 1 {
            "1 changed file".to_owned()
        } else {
            format!("{files} changed files")
        },
    }
}

/// The selectable comparisons in display order.
pub(crate) fn comparison_ids(sections: &[ReviewSection]) -> Vec<ComparisonId> {
    sections
        .iter()
        .flat_map(|section| section.rows.iter())
        .map(|row| row.id.clone())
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
