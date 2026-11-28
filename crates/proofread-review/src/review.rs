//! Reviews and the comparisons one review source supplies.
//!
//! A forge adapter translates its own hosting concepts into this shape: a
//! review has an identity and short human context, and offers one or more
//! explicit comparisons. The shape is deliberately small. It names nothing
//! about a particular forge, it holds no view state, and the comparisons it
//! carries are the same [`Comparison`] values the built-in sample and a Git
//! adapter supply, so the workspace presents them through one pipeline.
//!
//! Selection uses the stable [`ComparisonId`]: given an identity, a set finds
//! that comparison and the review it belongs to regardless of display order.

use crate::branch::PinnedRevision;
use crate::comparison::Comparison;
use crate::id::{ComparisonId, ReviewId};
use crate::source::ReviewSource;

/// The identity and short context of one review.
///
/// The title is the review's own one-line summary; the context is where it
/// sits, such as its repository, host, and base/head names. Both are supplied
/// by the review's source and are only ever displayed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewMetadata {
    id: ReviewId,
    title: String,
    context: String,
    description: String,
    revisions: Vec<ReviewRevision>,
}

/// One named revision a review rests on, such as a pull request's base or head.
///
/// The role says what the revision is to the review; the pinned revision keeps
/// the name the reviewer recognises and the full identity it resolved to, so
/// what is shown is exactly what is being read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRevision {
    role: String,
    revision: PinnedRevision,
}

impl ReviewRevision {
    /// Names `revision` as the review's `role` (for example `Base`).
    pub fn new(role: impl Into<String>, revision: PinnedRevision) -> Self {
        Self {
            role: role.into(),
            revision,
        }
    }

    /// What this revision is to the review.
    pub fn role(&self) -> &str {
        &self.role
    }

    /// The revision, by name and full identity.
    pub fn revision(&self) -> &PinnedRevision {
        &self.revision
    }
}

impl ReviewMetadata {
    /// Creates metadata from a stable identity, a title, and its context.
    pub fn new(id: ReviewId, title: impl Into<String>, context: impl Into<String>) -> Self {
        Self {
            id,
            title: title.into(),
            context: context.into(),
            description: String::new(),
            revisions: Vec::new(),
        }
    }

    /// Adds the author's longer description of the review.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Adds the exact revisions the review compares.
    pub fn with_revisions(mut self, revisions: impl IntoIterator<Item = ReviewRevision>) -> Self {
        self.revisions = revisions.into_iter().collect();
        self
    }

    /// The stable identity of this review.
    pub fn id(&self) -> &ReviewId {
        &self.id
    }

    /// The review's own one-line summary.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Where this review sits, as its source described it.
    pub fn context(&self) -> &str {
        &self.context
    }

    /// The author's longer description, or an empty string when there is none.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The exact revisions the review rests on, in the source's order.
    pub fn revisions(&self) -> &[ReviewRevision] {
        &self.revisions
    }
}

/// One review: its metadata and the comparisons it offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    metadata: ReviewMetadata,
    comparisons: Vec<Comparison>,
}

impl Review {
    /// Creates a review from its metadata and its ordered comparisons.
    pub fn new(
        metadata: ReviewMetadata,
        comparisons: impl IntoIterator<Item = Comparison>,
    ) -> Self {
        Self {
            metadata,
            comparisons: comparisons.into_iter().collect(),
        }
    }

    /// The review's identity and context.
    pub fn metadata(&self) -> &ReviewMetadata {
        &self.metadata
    }

    /// The comparisons this review offers, in its own order.
    pub fn comparisons(&self) -> &[Comparison] {
        &self.comparisons
    }

    /// One comparison of this review by its stable identity.
    pub fn comparison(&self, id: &ComparisonId) -> Option<&Comparison> {
        self.comparisons
            .iter()
            .find(|comparison| comparison.id() == id)
    }
}

/// All the reviews one source supplied, together with that source.
///
/// This is what the workspace displays after a source answers: the reviews in
/// the source's order, each with its own selectable comparisons. A source with
/// no reviews is an empty set, not an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewSet {
    source: ReviewSource,
    reviews: Vec<Review>,
}

impl ReviewSet {
    /// Creates a set from the source it describes and its ordered reviews.
    pub fn new(source: ReviewSource, reviews: impl IntoIterator<Item = Review>) -> Self {
        Self {
            source,
            reviews: reviews.into_iter().collect(),
        }
    }

    /// The source these reviews came from.
    pub fn source(&self) -> &ReviewSource {
        &self.source
    }

    /// The reviews, in the source's order.
    pub fn reviews(&self) -> &[Review] {
        &self.reviews
    }

    /// Whether the source supplied no reviews at all.
    pub fn is_empty(&self) -> bool {
        self.reviews.is_empty()
    }

    /// One review by its stable identity.
    pub fn review(&self, id: &ReviewId) -> Option<&Review> {
        self.reviews
            .iter()
            .find(|review| review.metadata().id() == id)
    }

    /// One comparison anywhere in the set, by its stable identity.
    pub fn comparison(&self, id: &ComparisonId) -> Option<&Comparison> {
        self.reviews.iter().find_map(|review| review.comparison(id))
    }

    /// The comparison and the review that offers it.
    pub fn review_of(&self, id: &ComparisonId) -> Option<(&Review, &Comparison)> {
        self.reviews
            .iter()
            .find_map(|review| review.comparison(id).map(|comparison| (review, comparison)))
    }

    /// The same set after a source read content it had not loaded: the file
    /// `file` of comparison `comparison` with the given sides' content, and
    /// nothing else changed. `None` when the set has no such file.
    pub fn with_file_content(
        &self,
        comparison: &ComparisonId,
        file: &crate::FileId,
        original: Option<crate::Content>,
        modified: Option<crate::Content>,
    ) -> Option<Self> {
        let loaded = self
            .comparison(comparison)?
            .file(file)?
            .with_content(original, modified);
        let reviews = self
            .reviews
            .iter()
            .map(|review| match review.comparison(comparison) {
                Some(held) => Review {
                    metadata: review.metadata.clone(),
                    comparisons: review
                        .comparisons
                        .iter()
                        .map(|other| {
                            if other.id() == held.id() {
                                held.with_file(loaded.clone())
                            } else {
                                other.clone()
                            }
                        })
                        .collect(),
                },
                None => review.clone(),
            });
        Some(Self::new(self.source.clone(), reviews))
    }

    /// Every comparison in the set, in review then comparison order.
    pub fn comparisons(&self) -> impl Iterator<Item = &Comparison> {
        self.reviews
            .iter()
            .flat_map(|review| review.comparisons().iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparison::{ChangedFile, Content, FileSide, Snapshot};
    use crate::id::{FileId, ReviewSourceId, SnapshotId};
    use crate::source::SourceProvenance;

    fn comparison(id: &str) -> Comparison {
        Comparison::new(
            ComparisonId::new(id),
            Snapshot::new(SnapshotId::new(format!("{id}/a")), "Base"),
            Snapshot::new(SnapshotId::new(format!("{id}/b")), "Head"),
            [ChangedFile::new(
                FileId::new("notes.txt"),
                FileSide::present("notes.txt", Content::text("old")),
                FileSide::present("notes.txt", Content::text("new")),
            )],
        )
    }

    fn metadata(id: &str, title: &str) -> ReviewMetadata {
        ReviewMetadata::new(ReviewId::new(id), title, "owner/repo · open · main ← topic")
    }

    fn set() -> ReviewSet {
        ReviewSet::new(
            ReviewSource::new(
                ReviewSourceId::new("forge/fixture"),
                "Fixture forge",
                SourceProvenance::Extension,
            ),
            [
                Review::new(metadata("review/1", "First"), [comparison("comparison/1")]),
                Review::new(
                    metadata("review/2", "Second"),
                    [comparison("comparison/2"), comparison("comparison/3")],
                ),
            ],
        )
    }

    #[test]
    fn reviews_keep_the_order_and_metadata_their_source_supplied() {
        let set = set();
        let titles: Vec<_> = set
            .reviews()
            .iter()
            .map(|review| review.metadata().title())
            .collect();
        assert_eq!(titles, ["First", "Second"]);
        assert_eq!(set.source().title(), "Fixture forge");
        assert_eq!(set.source().provenance(), SourceProvenance::Extension);
        assert!(!set.is_empty());
    }

    #[test]
    fn a_comparison_is_found_by_identity_with_the_review_that_offers_it() {
        let set = set();
        let id = ComparisonId::new("comparison/3");
        let (review, comparison) = set
            .review_of(&id)
            .expect("the third comparison belongs to the second review");
        assert_eq!(review.metadata().id(), &ReviewId::new("review/2"));
        assert_eq!(comparison.id(), &id);
        assert_eq!(
            set.comparison(&id).map(Comparison::id),
            Some(&id),
            "lookup does not depend on list position"
        );
        assert!(
            set.comparison(&ComparisonId::new("comparison/none"))
                .is_none(),
            "an identity this source never supplied is not found"
        );
    }

    #[test]
    fn an_empty_set_is_a_source_with_no_reviews() {
        let set = ReviewSet::new(
            ReviewSource::new(
                ReviewSourceId::new("forge/empty"),
                "Empty forge",
                SourceProvenance::Extension,
            ),
            [],
        );
        assert!(set.is_empty());
        assert_eq!(set.comparisons().count(), 0);
    }

    #[test]
    fn a_review_carries_its_description_and_the_exact_revisions_it_compares() {
        let plain = ReviewMetadata::new(ReviewId::new("review/1"), "Title", "Context");
        assert_eq!(plain.description(), "");
        assert!(plain.revisions().is_empty());

        let described = plain
            .with_description("Why this change exists.\n\nMore detail.")
            .with_revisions([
                ReviewRevision::new("Base", PinnedRevision::new("main", "a".repeat(40))),
                ReviewRevision::new("Head", PinnedRevision::new("topic", "b".repeat(40))),
            ]);
        assert_eq!(
            described.description(),
            "Why this change exists.\n\nMore detail."
        );
        let roles: Vec<&str> = described
            .revisions()
            .iter()
            .map(ReviewRevision::role)
            .collect();
        assert_eq!(roles, ["Base", "Head"]);
        assert_eq!(described.revisions()[1].revision().id(), "b".repeat(40));
        assert_eq!(described.revisions()[1].revision().name(), "topic");
    }
}
