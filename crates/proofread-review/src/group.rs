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

    /// How many destinations this reference contributes to its group.
    pub fn member_count(&self) -> usize {
        self.files.len().max(1)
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

    /// How many destinations this group selects.
    ///
    /// Each reference contributes one destination per selected file, in the
    /// provider's reference order and the provider's file order; a reference
    /// that selects no file contributes the comparison itself. Selecting the
    /// group enters at the first of these and can move through all of them, so
    /// no reference or file the provider named is unreachable.
    pub fn member_count(&self) -> usize {
        self.references
            .iter()
            .map(GroupReference::member_count)
            .sum()
    }

    /// One destination by its position in the group's own order.
    ///
    /// The position orders navigation only: a member's identity is still the
    /// comparison, snapshot pair, and file it names, so reordering or
    /// re-selecting cannot redirect it.
    pub fn member(&self, index: usize) -> Option<GroupMember<'_>> {
        let mut remaining = index;
        for reference in &self.references {
            let count = reference.member_count();
            if remaining < count {
                return Some(GroupMember {
                    reference,
                    file: reference.files.get(remaining),
                });
            }
            remaining -= count;
        }
        None
    }

    /// Every destination of this group, in provider order.
    pub fn members(&self) -> impl Iterator<Item = GroupMember<'_>> {
        (0..self.member_count()).filter_map(|index| self.member(index))
    }
}

/// One ordered destination of a group: a reference and, when it selects files,
/// which of them.
///
/// The member borrows the group's own reference, so navigating members never
/// copies or re-resolves a destination against anything but the identities the
/// provider supplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupMember<'a> {
    reference: &'a GroupReference,
    file: Option<&'a FileId>,
}

impl<'a> GroupMember<'a> {
    /// The reference this destination belongs to.
    pub fn reference(&self) -> &'a GroupReference {
        self.reference
    }

    /// The comparison this destination names.
    pub fn comparison(&self) -> &'a ComparisonId {
        self.reference.comparison()
    }

    /// The original snapshot identity the destination was computed against.
    pub fn original(&self) -> &'a SnapshotId {
        self.reference.original()
    }

    /// The modified snapshot identity the destination was computed against.
    pub fn modified(&self) -> &'a SnapshotId {
        self.reference.modified()
    }

    /// The file this destination selects, or `None` for the comparison itself.
    pub fn file(&self) -> Option<&'a FileId> {
        self.file
    }

    /// Whether this destination still names exactly `comparison`.
    pub fn resolves_against(&self, comparison: &Comparison) -> bool {
        self.reference.matches(comparison)
            && self.file.is_none_or(|file| comparison.file(file).is_some())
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
