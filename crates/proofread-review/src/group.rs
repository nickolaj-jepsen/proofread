use crate::{Comparison, ComparisonId, FileId, GroupId, SnapshotId};

pub const REVIEW_GROUP_CONTRACT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupReference {
    comparison: ComparisonId,
    original: SnapshotId,
    modified: SnapshotId,
    files: Vec<FileId>,
}

impl GroupReference {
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

    pub fn comparison(&self) -> &ComparisonId {
        &self.comparison
    }

    pub fn original(&self) -> &SnapshotId {
        &self.original
    }

    pub fn modified(&self) -> &SnapshotId {
        &self.modified
    }

    pub fn files(&self) -> &[FileId] {
        &self.files
    }

    pub fn first_file(&self) -> Option<&FileId> {
        self.files.first()
    }

    pub fn matches(&self, comparison: &Comparison) -> bool {
        comparison.id() == &self.comparison
            && comparison.original().id() == &self.original
            && comparison.modified().id() == &self.modified
    }

    pub fn resolves_against(&self, comparison: &Comparison) -> bool {
        self.matches(comparison)
            && self
                .files
                .iter()
                .all(|file| comparison.file(file).is_some())
    }

    pub fn member_count(&self) -> usize {
        self.files.len().max(1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewGroup {
    id: GroupId,
    title: String,
    explanation: Option<String>,
    references: Vec<GroupReference>,
}

impl ReviewGroup {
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

    pub fn with_explanation(mut self, explanation: impl Into<String>) -> Self {
        self.explanation = Some(explanation.into());
        self
    }

    pub fn id(&self) -> &GroupId {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn explanation(&self) -> Option<&str> {
        self.explanation.as_deref()
    }

    pub fn references(&self) -> &[GroupReference] {
        &self.references
    }

    pub fn first_reference(&self) -> Option<&GroupReference> {
        self.references.first()
    }

    pub fn member_count(&self) -> usize {
        self.references
            .iter()
            .map(GroupReference::member_count)
            .sum()
    }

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

    pub fn members(&self) -> impl Iterator<Item = GroupMember<'_>> {
        (0..self.member_count()).filter_map(|index| self.member(index))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupMember<'a> {
    reference: &'a GroupReference,
    file: Option<&'a FileId>,
}

impl<'a> GroupMember<'a> {
    pub fn reference(&self) -> &'a GroupReference {
        self.reference
    }

    pub fn comparison(&self) -> &'a ComparisonId {
        self.reference.comparison()
    }

    pub fn original(&self) -> &'a SnapshotId {
        self.reference.original()
    }

    pub fn modified(&self) -> &'a SnapshotId {
        self.reference.modified()
    }

    pub fn file(&self) -> Option<&'a FileId> {
        self.file
    }

    pub fn resolves_against(&self, comparison: &Comparison) -> bool {
        self.reference.matches(comparison)
            && self.file.is_none_or(|file| comparison.file(file).is_some())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewGroups {
    groups: Vec<ReviewGroup>,
}

impl ReviewGroups {
    pub fn new(groups: impl IntoIterator<Item = ReviewGroup>) -> Self {
        Self {
            groups: groups.into_iter().collect(),
        }
    }

    pub fn groups(&self) -> &[ReviewGroup] {
        &self.groups
    }

    pub fn group(&self, id: &GroupId) -> Option<&ReviewGroup> {
        self.groups.iter().find(|group| group.id() == id)
    }

    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}
