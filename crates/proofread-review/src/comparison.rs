//! Comparisons, their two snapshots, and the changed files inside them.

use std::sync::Arc;

use crate::id::{ComparisonId, FileId, SnapshotId};

/// A named version of the reviewed artifacts, such as a parent commit or an
/// empty baseline.
///
/// The label is supplied by the source for humans; identity is the
/// [`SnapshotId`]. Both sides of a comparison are always explicit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    id: SnapshotId,
    label: String,
}

impl Snapshot {
    /// Creates a snapshot from its identity and human-readable label.
    pub fn new(id: SnapshotId, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
        }
    }

    /// The stable identity of this snapshot.
    pub fn id(&self) -> &SnapshotId {
        &self.id
    }

    /// The label a source supplies for humans.
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// Approved non-text artifact content of one file side.
///
/// The bytes are opaque to the review layer: a source supplies them already
/// approved, together with the media type and schema its owner declares. No
/// part of the host interprets or compares them; a specialized tool receives
/// them and parses its own format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactContent {
    media_type: Arc<str>,
    schema: Arc<str>,
    bytes: Arc<[u8]>,
}

impl ArtifactContent {
    /// Creates approved artifact content with its declared identity.
    pub fn new(
        media_type: impl Into<Arc<str>>,
        schema: impl Into<Arc<str>>,
        bytes: impl Into<Arc<[u8]>>,
    ) -> Self {
        Self {
            media_type: media_type.into(),
            schema: schema.into(),
            bytes: bytes.into(),
        }
    }

    /// The media type the source declares for these bytes.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// The schema the source declares for these bytes.
    pub fn schema(&self) -> &str {
        &self.schema
    }

    /// The approved bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// How many bytes this artifact carries.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether this artifact carries no bytes.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// A file side a source can describe without supplying its bytes.
///
/// A repository blob the source did not load — a binary file, a side larger
/// than the reader's bound, or a submodule pointer — is present in its
/// snapshot: it is not missing, and it is not an empty file. The declared
/// media type, schema, and size are the facts the source has; a comparison
/// tool reports that it cannot present the content instead of inventing a
/// change it never saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnloadedContent {
    media_type: Arc<str>,
    schema: Arc<str>,
    size: Option<u64>,
}

impl UnloadedContent {
    /// Creates a description of content the source has not loaded, with the
    /// size that content really has.
    pub fn new(media_type: impl Into<Arc<str>>, schema: impl Into<Arc<str>>, size: u64) -> Self {
        Self {
            media_type: media_type.into(),
            schema: schema.into(),
            size: Some(size),
        }
    }

    /// Creates a description of content whose size the source cannot report.
    ///
    /// An object that cannot be read at all is described this way: the side
    /// exists, but neither its bytes nor its size are known, and saying "0
    /// bytes" would be a claim the source cannot make.
    pub fn unknown_size(media_type: impl Into<Arc<str>>, schema: impl Into<Arc<str>>) -> Self {
        Self {
            media_type: media_type.into(),
            schema: schema.into(),
            size: None,
        }
    }

    /// The media type the source declares for this content.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// The schema the source declares for this content.
    pub fn schema(&self) -> &str {
        &self.schema
    }

    /// How many bytes this content has in its source, when the source can say.
    pub fn size(&self) -> Option<u64> {
        self.size
    }
}

/// Approved artifact content of one file side.
///
/// Content arrives from the owning source already approved for review. The
/// review layer never opens a repository, index, or working file to obtain it,
/// so a Git adapter, a plugin, or built-in sample data can supply the same
/// shapes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Content {
    /// Text supplied by the source.
    Text(Arc<str>),
    /// Opaque structured or binary artifact bytes with a declared identity.
    Artifact(ArtifactContent),
    /// Content the source describes but has not loaded.
    ///
    /// The side exists; its bytes are simply not part of this review, so no
    /// tool may present it as text or as an empty file.
    Unloaded(UnloadedContent),
}

impl Content {
    /// The media type of source-supplied text.
    pub const TEXT_MEDIA_TYPE: &'static str = "text/plain";

    /// The schema of source-supplied text.
    pub const TEXT_SCHEMA: &'static str = "text/plain";

    /// Wraps source-supplied text.
    pub fn text(text: impl Into<Arc<str>>) -> Self {
        Self::Text(text.into())
    }

    /// Wraps approved artifact bytes with the identity their source declares.
    pub fn artifact(
        media_type: impl Into<Arc<str>>,
        schema: impl Into<Arc<str>>,
        bytes: impl Into<Arc<[u8]>>,
    ) -> Self {
        Self::Artifact(ArtifactContent::new(media_type, schema, bytes))
    }

    /// Describes content the source has not loaded, with the size it really
    /// has.
    pub fn unloaded(
        media_type: impl Into<Arc<str>>,
        schema: impl Into<Arc<str>>,
        size: u64,
    ) -> Self {
        Self::Unloaded(UnloadedContent::new(media_type, schema, size))
    }

    /// Describes content whose size the source cannot report.
    ///
    /// An object nobody could read is described this way: a size is a fact, and
    /// "0 bytes" would claim the file is empty.
    pub fn unloaded_unknown_size(
        media_type: impl Into<Arc<str>>,
        schema: impl Into<Arc<str>>,
    ) -> Self {
        Self::Unloaded(UnloadedContent::unknown_size(media_type, schema))
    }

    /// The text content, when this side is text.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Artifact(_) | Self::Unloaded(_) => None,
        }
    }

    /// The artifact, when this side is a non-text artifact.
    pub fn as_artifact(&self) -> Option<&ArtifactContent> {
        match self {
            Self::Text(_) | Self::Unloaded(_) => None,
            Self::Artifact(artifact) => Some(artifact),
        }
    }

    /// The description of content the source did not load, when this side is
    /// one.
    pub fn as_unloaded(&self) -> Option<&UnloadedContent> {
        match self {
            Self::Unloaded(unloaded) => Some(unloaded),
            Self::Text(_) | Self::Artifact(_) => None,
        }
    }

    /// The media type this side declares.
    pub fn media_type(&self) -> &str {
        match self {
            Self::Text(_) => Self::TEXT_MEDIA_TYPE,
            Self::Artifact(artifact) => artifact.media_type(),
            Self::Unloaded(unloaded) => unloaded.media_type(),
        }
    }

    /// The schema this side declares.
    pub fn schema(&self) -> &str {
        match self {
            Self::Text(_) => Self::TEXT_SCHEMA,
            Self::Artifact(artifact) => artifact.schema(),
            Self::Unloaded(unloaded) => unloaded.schema(),
        }
    }

    /// The approved bytes of this side.
    ///
    /// Empty for [`Content::Unloaded`]: no bytes were supplied, and the
    /// declared size is what the source reports.
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Artifact(artifact) => artifact.bytes(),
            Self::Unloaded(_) => &[],
        }
    }
}

/// Where one side of a changed file lived and the content it had there.
///
/// The path belongs to the side, so a file that moved can report the path it
/// had on each side without a separate rename vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersion {
    path: String,
    content: Content,
}

impl FileVersion {
    /// Creates one side from its path and approved content.
    pub fn new(path: impl Into<String>, content: Content) -> Self {
        Self {
            path: path.into(),
            content,
        }
    }

    /// The path this side had.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The content this side had.
    pub fn content(&self) -> &Content {
        &self.content
    }
}

/// One side of a changed file.
///
/// A missing side is explicit: an added file has no original, a deleted file
/// has no modified side. Presentation and tools derive that from the side
/// itself instead of guessing it from display text.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileSide {
    /// This side of the file does not exist in its snapshot.
    Missing,
    /// This side exists with a path and approved content.
    Present(FileVersion),
}

impl FileSide {
    /// A side that exists in its snapshot.
    pub fn present(path: impl Into<String>, content: Content) -> Self {
        Self::Present(FileVersion::new(path, content))
    }

    /// Whether the file is absent from this snapshot.
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    /// The side's path and content, when it exists.
    pub fn version(&self) -> Option<&FileVersion> {
        match self {
            Self::Missing => None,
            Self::Present(version) => Some(version),
        }
    }
}

/// How a file changed, derived from its two explicit sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FileStatus {
    /// The file exists only in the modified snapshot.
    Added,
    /// The file exists only in the original snapshot.
    Deleted,
    /// The file exists in both snapshots.
    Modified,
}

/// One changed file of a comparison, identified by a stable [`FileId`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    id: FileId,
    original: FileSide,
    modified: FileSide,
}

impl ChangedFile {
    /// Creates a changed file from its identity and both explicit sides.
    ///
    /// A file missing from both sides is not a change; the debug assertion
    /// catches a source that builds one.
    pub fn new(id: FileId, original: FileSide, modified: FileSide) -> Self {
        debug_assert!(
            !(original.is_missing() && modified.is_missing()),
            "a changed file needs at least one present side: {id}"
        );
        Self {
            id,
            original,
            modified,
        }
    }

    /// The stable identity of this file within its comparison.
    pub fn id(&self) -> &FileId {
        &self.id
    }

    /// The original side, or [`FileSide::Missing`] for an added file.
    pub fn original(&self) -> &FileSide {
        &self.original
    }

    /// The modified side, or [`FileSide::Missing`] for a deleted file.
    pub fn modified(&self) -> &FileSide {
        &self.modified
    }

    /// How this file changed, derived from its sides.
    pub fn status(&self) -> FileStatus {
        match (self.original.is_missing(), self.modified.is_missing()) {
            (true, false) => FileStatus::Added,
            (false, true) => FileStatus::Deleted,
            _ => FileStatus::Modified,
        }
    }

    /// The path to show for this file: the modified path, or the original path
    /// of a deleted file.
    pub fn path(&self) -> &str {
        self.modified
            .version()
            .or_else(|| self.original.version())
            .map_or("", FileVersion::path)
    }
}

/// One explicit original/modified snapshot pair and its changed files.
///
/// A comparison is not necessarily a commit or a unified patch: stacked-PR
/// groupings and forge reviews can supply their own snapshot pairs later. The
/// two snapshots are always named, and the file list carries its own stable
/// identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    id: ComparisonId,
    original: Snapshot,
    modified: Snapshot,
    files: Vec<ChangedFile>,
}

impl Comparison {
    /// Creates a comparison from its identity, both snapshots, and its files.
    pub fn new(
        id: ComparisonId,
        original: Snapshot,
        modified: Snapshot,
        files: impl IntoIterator<Item = ChangedFile>,
    ) -> Self {
        Self {
            id,
            original,
            modified,
            files: files.into_iter().collect(),
        }
    }

    /// The stable identity of this comparison.
    pub fn id(&self) -> &ComparisonId {
        &self.id
    }

    /// The original snapshot the review compares from.
    pub fn original(&self) -> &Snapshot {
        &self.original
    }

    /// The modified snapshot the review compares to.
    pub fn modified(&self) -> &Snapshot {
        &self.modified
    }

    /// The changed files, in the order the source presents them.
    pub fn files(&self) -> &[ChangedFile] {
        &self.files
    }

    /// One changed file by its stable identity.
    pub fn file(&self, id: &FileId) -> Option<&ChangedFile> {
        self.files.iter().find(|file| file.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_the_source_describes_without_loading_keeps_its_declared_identity() {
        let content = Content::unloaded("application/octet-stream", "git/blob", 5_242_880);
        assert_eq!(content.media_type(), "application/octet-stream");
        assert_eq!(content.schema(), "git/blob");
        assert_eq!(
            content.as_text(),
            None,
            "a described side is not text a tool may present"
        );
        assert!(content.as_artifact().is_none(), "no bytes were supplied");
        let unloaded = content
            .as_unloaded()
            .expect("the side reports that it was not loaded");
        assert_eq!(unloaded.media_type(), "application/octet-stream");
        assert_eq!(unloaded.schema(), "git/blob");
        assert_eq!(unloaded.size(), Some(5_242_880));
    }

    #[test]
    fn content_whose_size_is_unknown_does_not_claim_zero_bytes() {
        let content =
            Content::unloaded_unknown_size("application/octet-stream", "git/blob/unreadable");
        let unloaded = content.as_unloaded().expect("still a described side");
        assert_eq!(unloaded.media_type(), "application/octet-stream");
        assert_eq!(unloaded.schema(), "git/blob/unreadable");
        assert_eq!(
            unloaded.size(),
            None,
            "a side nobody could read reports no size rather than 0 bytes"
        );
    }
}
