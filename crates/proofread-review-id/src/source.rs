use crate::ReviewSourceId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SourceProvenance {
    Sample,
    Extension,
    Repository,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewSource {
    id: ReviewSourceId,
    title: String,
    provenance: SourceProvenance,
}

impl ReviewSource {
    pub fn new(id: ReviewSourceId, title: impl Into<String>, provenance: SourceProvenance) -> Self {
        Self {
            id,
            title: title.into(),
            provenance,
        }
    }

    pub fn id(&self) -> &ReviewSourceId {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn provenance(&self) -> SourceProvenance {
        self.provenance
    }
}
