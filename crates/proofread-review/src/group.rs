//! Review groups: ordered review metadata over explicit comparisons.
//!
//! A group is neither a commit nor a patch. It carries its own stable
//! identity, a title, an optional explanation, and one or more explicit
//! references, so a grouping provider can organize a review around meaning
//! without rewriting Git history or partitioning one comparison. Groups keep
//! the order their provider supplied and may overlap: two groups can select
//! different files of the same comparison, and references may name different
//! original/modified snapshot pairs.
//!
//! A reference is resolved by identity, never by position. It names the
//! comparison, both snapshot identities, and the files it selects; a
//! comparison that now pairs other snapshots is a different comparison and is
//! refused rather than rebound to whatever currently sits at that place in a
//! list.

use crate::{Comparison, ComparisonId, FileId, GroupId, SnapshotId};

/// The version of the review-group contract a provider and host exchange.
///
/// Bumped when the shape of a group or a reference changes. A host that does
/// not recognise the version refuses the result rather than guessing.
pub const REVIEW_GROUP_CONTRACT_VERSION: u32 = 1;

/// One group's explicit reference to a comparison and the files it selects.
///
/// An empty file list refers to the comparison as a whole. The snapshot
/// identities are carried so a reference cannot be silently resolved against
/// a comparison that later pairs different snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupReference {
    comparison: ComparisonId,
    original: SnapshotId,
    modified: SnapshotId,
    files: Vec<FileId>,
}

impl GroupReference {
    /// Creates a reference to one comparison, its snapshot pair, and the
    /// selected files (possibly none).
    pub fn new(
        comparison: ComparisonId,
        original: SnapshotId,
        modified: SnapshotId,
        files: impl IntoIterator<Item = FileId>,
    ) -> Self {
        Self {
            comparison,
            original,
            modified,
            files: files.into_iter().collect(),
        }
    }

    /// The comparison this reference names.
    pub fn comparison(&self) -> &ComparisonId {
        &self.comparison
    }

    /// The original snapshot identity the reference was computed against.
    pub fn original(&self) -> &SnapshotId {
        &self.original
    }

    /// The modified snapshot identity the reference was computed against.
    pub fn modified(&self) -> &SnapshotId {
        &self.modified
    }

    /// The files this reference selects, in the provider's order.
    pub fn files(&self) -> &[FileId] {
        &self.files
    }

    /// The first selected file, which is where selecting the group lands.
    ///
    /// A reference to a whole comparison selects no file; the comparison's own
    /// default selection applies.
    pub fn first_file(&self) -> Option<&FileId> {
        self.files.first()
    }

    /// Whether this reference still names exactly `comparison`.
    ///
    /// The identity and both snapshot identities must match; a comparison that
    /// pairs other originals or modifieds is not the one referenced.
    pub fn matches(&self, comparison: &Comparison) -> bool {
        comparison.id() == &self.comparison
            && comparison.original().id() == &self.original
            && comparison.modified().id() == &self.modified
    }

    /// Whether this reference resolves against `comparison` at all: the
    /// snapshot pair matches and every selected file is part of it.
    pub fn resolves_against(&self, comparison: &Comparison) -> bool {
        self.matches(comparison)
            && self
                .files
                .iter()
                .all(|file| comparison.file(file).is_some())
    }
}

/// One review group: stable identity, title, optional explanation, and its
/// ordered references.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewGroup {
    id: GroupId,
    title: String,
    explanation: Option<String>,
    references: Vec<GroupReference>,
}

impl ReviewGroup {
    /// Creates a group from its identity, title, and ordered references.
    ///
    /// A group with no reference organizes nothing; the debug assertion
    /// catches a provider that builds one.
    pub fn new(
        id: GroupId,
        title: impl Into<String>,
        references: impl IntoIterator<Item = GroupReference>,
    ) -> Self {
        let references: Vec<GroupReference> = references.into_iter().collect();
        debug_assert!(
            !references.is_empty(),
            "a review group needs at least one reference: {id}"
        );
        Self {
            id,
            title: title.into(),
            explanation: None,
            references,
        }
    }

    /// Adds the group's explanation, shown when the group is selected.
    pub fn with_explanation(mut self, explanation: impl Into<String>) -> Self {
        self.explanation = Some(explanation.into());
        self
    }

    /// The group's stable identity, which selection stores.
    pub fn id(&self) -> &GroupId {
        &self.id
    }

    /// The title the review outline shows.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The provider's explanation, when it supplied one.
    pub fn explanation(&self) -> Option<&str> {
        self.explanation.as_deref()
    }

    /// The references this group carries, in provider order.
    pub fn references(&self) -> &[GroupReference] {
        &self.references
    }

    /// The reference a selection of this group enters at.
    pub fn first_reference(&self) -> Option<&GroupReference> {
        self.references.first()
    }
}

/// The ordered groups one provider returned for one review.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewGroups {
    groups: Vec<ReviewGroup>,
}

impl ReviewGroups {
    /// Creates the ordered group list exactly as the provider supplied it.
    pub fn new(groups: impl IntoIterator<Item = ReviewGroup>) -> Self {
        Self {
            groups: groups.into_iter().collect(),
        }
    }

    /// The groups, in provider order.
    pub fn groups(&self) -> &[ReviewGroup] {
        &self.groups
    }

    /// One group by its stable identity.
    pub fn group(&self, id: &GroupId) -> Option<&ReviewGroup> {
        self.groups.iter().find(|group| group.id() == id)
    }

    /// How many groups this review has.
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    /// Whether the provider returned no group.
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}
