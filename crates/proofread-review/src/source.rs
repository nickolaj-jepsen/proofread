//! Who supplied a review, stated honestly.

use crate::id::ReviewSourceId;

/// What kind of data a review source holds.
///
/// The workspace must never present sample data as an opened repository, so
/// provenance is part of the source contract rather than a display detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SourceProvenance {
    /// Deterministic data shipped with the application for review and testing.
    Sample,
}

/// An open review source: a stable identity, a title, and its provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewSource {
    id: ReviewSourceId,
    title: String,
    provenance: SourceProvenance,
}

impl ReviewSource {
    /// Creates a source from its identity, human-readable title, and provenance.
    pub fn new(id: ReviewSourceId, title: impl Into<String>, provenance: SourceProvenance) -> Self {
        Self {
            id,
            title: title.into(),
            provenance,
        }
    }

    /// The stable identity of this source.
    pub fn id(&self) -> &ReviewSourceId {
        &self.id
    }

    /// The title the workspace shows for this source.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// What kind of data this source holds.
    pub fn provenance(&self) -> SourceProvenance {
        self.provenance
    }
}
