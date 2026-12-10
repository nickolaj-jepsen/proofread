//! Comparisons, their two snapshots, and the changed files inside them.

use std::sync::Arc;

use crate::id::{ComparisonId, FileId, SnapshotId};

/// A named version of the reviewed artifacts, such as a parent commit or an
/// empty baseline.
///
/// The label is supplied by the source for humans; identity is the
/// [`SnapshotId`]. Both sides of a comparison are always explicit.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtifactContent {
    media_type: Arc<str>,
    schema: Arc<str>,
    /// Canonical base64 when serialized, refused over [`crate::MAX_ARTIFACT_SIDE_BYTES`].
    #[serde(with = "crate::wire::artifact_bytes")]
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
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnloadedContent {
    media_type: Arc<str>,
    schema: Arc<str>,
    size: Option<u64>,
    later: Option<ReadLater>,
}

/// Where a source can read content it did not load, when it is asked to.
///
/// The review model never interprets it: the source that declared it is the
/// one that knows how to follow it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadLater {
    path: Arc<str>,
    accept: Option<Arc<str>>,
}

impl ReadLater {
    /// Names where the content can be read, and how it is asked for.
    pub fn new(path: impl Into<Arc<str>>, accept: Option<Arc<str>>) -> Self {
        Self {
            path: path.into(),
            accept,
        }
    }

    /// Where the content can be read, as the source named it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The media type the content is asked for as, when the source named one.
    pub fn accept(&self) -> Option<&str> {
        self.accept.as_deref()
    }
}

impl UnloadedContent {
    /// Creates a description of content the source has not loaded, with the
    /// size that content really has.
    pub fn new(media_type: impl Into<Arc<str>>, schema: impl Into<Arc<str>>, size: u64) -> Self {
        Self {
            media_type: media_type.into(),
            schema: schema.into(),
            size: Some(size),
            later: None,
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
            later: None,
        }
    }

    /// Says the source can read this content when it is asked to, so a reader
    /// can ask for it when the file is opened instead of having it up front.
    pub fn read_later(mut self, later: ReadLater) -> Self {
        self.later = Some(later);
        self
    }

    /// Where the content can be read when it is wanted, if the source said.
    pub fn later(&self) -> Option<&ReadLater> {
        self.later.as_ref()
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
///
/// The set is closed: the review layer derives its content identities from
/// every variant, so adding one is a deliberate workspace-wide change rather
/// than an additive one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Content {
    /// Text supplied by the source. A serialized side over
    /// [`crate::MAX_TEXT_SIDE_BYTES`] is refused when it is read.
    Text(#[serde(deserialize_with = "crate::wire::bounded_text")] Arc<str>),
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

    /// Describes text the source has not loaded and will read when asked: its
    /// size is not known yet.
    pub fn unloaded_to_read_later(later: ReadLater) -> Self {
        Self::Unloaded(
            UnloadedContent::unknown_size(Self::TEXT_MEDIA_TYPE, Self::TEXT_SCHEMA)
                .read_later(later),
        )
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

/// Facts a source declares about one side of a changed file besides its
/// content: the source's own identity for that content and the mode it is
/// stored with.
///
/// Both are opaque tokens. The review model never interprets them; a
/// presentation uses them to describe a change it cannot express as text (a
/// rename, a mode change, a binary artifact) instead of claiming there is no
/// change. A source that has no such facts supplies none.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SideFacts {
    identity: Option<Arc<str>>,
    mode: Option<Arc<str>>,
}

impl SideFacts {
    /// Creates a side's facts from what the source can state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares the source's own identity for this side's content.
    pub fn with_identity(mut self, identity: impl Into<Arc<str>>) -> Self {
        self.identity = Some(identity.into());
        self
    }

    /// Declares the mode this side is stored with.
    pub fn with_mode(mut self, mode: impl Into<Arc<str>>) -> Self {
        self.mode = Some(mode.into());
        self
    }

    /// The source's identity for this side's content.
    pub fn identity(&self) -> Option<&str> {
        self.identity.as_deref()
    }

    /// The mode this side is stored with.
    pub fn mode(&self) -> Option<&str> {
        self.mode.as_deref()
    }
}

/// Where one side of a changed file lived and the content it had there.
///
/// The path belongs to the side, so a file that moved can report the path it
/// had on each side without a separate rename vocabulary.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileVersion {
    path: String,
    content: Content,
    facts: SideFacts,
}

impl FileVersion {
    /// Creates one side from its path and approved content.
    pub fn new(path: impl Into<String>, content: Content) -> Self {
        Self {
            path: path.into(),
            content,
            facts: SideFacts::new(),
        }
    }

    /// Creates one side with the facts its source declares about it.
    pub fn with_facts(path: impl Into<String>, content: Content, facts: SideFacts) -> Self {
        Self {
            path: path.into(),
            content,
            facts,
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

    /// The source's identity for this side's content, when it declared one.
    pub fn identity(&self) -> Option<&str> {
        self.facts.identity()
    }

    /// The mode this side is stored with, when its source declared one.
    pub fn mode(&self) -> Option<&str> {
        self.facts.mode()
    }
}

/// One side of a changed file.
///
/// A missing side is explicit: an added file has no original, a deleted file
/// has no modified side. Presentation and tools derive that from the side
/// itself instead of guessing it from display text.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

    /// A side that exists in its snapshot, with the facts its source declares.
    pub fn present_with(path: impl Into<String>, content: Content, facts: SideFacts) -> Self {
        Self::Present(FileVersion::with_facts(path, content, facts))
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

/// How a file changed, derived from its two explicit sides and the facts their
/// source declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FileStatus {
    /// The file exists only in the modified snapshot.
    Added,
    /// The file exists only in the original snapshot.
    Deleted,
    /// The file exists in both snapshots with the same path.
    Modified,
    /// The file exists in both snapshots under different paths.
    Renamed,
    /// Both sides declare a mode, the modes differ, and the content they hold
    /// is proven the same (equal declared identities, or equal loaded bytes).
    ModeChanged,
}

/// One changed file of a comparison, identified by a stable [`FileId`].
///
/// A serialized file missing from both sides is refused when it is read.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "ChangedFileFields")]
pub struct ChangedFile {
    id: FileId,
    original: FileSide,
    modified: FileSide,
}

/// A [`ChangedFile`]'s fields as they are read, before they are checked.
#[derive(serde::Deserialize)]
struct ChangedFileFields {
    id: FileId,
    original: FileSide,
    modified: FileSide,
}

impl TryFrom<ChangedFileFields> for ChangedFile {
    type Error = String;

    fn try_from(fields: ChangedFileFields) -> Result<Self, Self::Error> {
        if fields.original.is_missing() && fields.modified.is_missing() {
            return Err(format!(
                "changed file {} is missing from both sides",
                fields.id
            ));
        }
        Ok(Self::new(fields.id, fields.original, fields.modified))
    }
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

    /// The same file with content its source has now read: each given content
    /// replaces that side's (a missing side stays missing), and every path,
    /// mode and content identity stays exactly as it was.
    pub fn with_content(&self, original: Option<Content>, modified: Option<Content>) -> Self {
        let swap = |side: &FileSide, content: Option<Content>| match (side, content) {
            (FileSide::Present(version), Some(content)) => FileSide::Present(FileVersion {
                path: version.path.clone(),
                content,
                facts: version.facts.clone(),
            }),
            (side, _) => side.clone(),
        };
        Self {
            id: self.id.clone(),
            original: swap(&self.original, original),
            modified: swap(&self.modified, modified),
        }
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
        match (self.original.version(), self.modified.version()) {
            (None, Some(_)) => FileStatus::Added,
            (Some(_), None) => FileStatus::Deleted,
            (Some(original), Some(modified)) => {
                if original.path() != modified.path() {
                    FileStatus::Renamed
                } else if self.modes_differ() && self.content_is_unchanged() {
                    // A mode change is only claimed from two declared modes
                    // that really differ, over content both sides prove equal.
                    FileStatus::ModeChanged
                } else {
                    FileStatus::Modified
                }
            }
            (None, None) => FileStatus::Modified,
        }
    }

    /// Whether the source declared a mode for every side this file has.
    ///
    /// Without that, a mode-only change to the file cannot be told from no
    /// change, and a coverage mark cannot be compared on mode.
    pub fn modes_known(&self) -> bool {
        [&self.original, &self.modified]
            .into_iter()
            .filter_map(FileSide::version)
            .all(|version| version.mode().is_some())
    }

    /// Whether both sides declare modes, and they differ.
    ///
    /// A mode nobody declared proves nothing: a source that does not know the
    /// mode must not have a metadata change invented for it.
    fn modes_differ(&self) -> bool {
        let (Some(original), Some(modified)) = (self.original.version(), self.modified.version())
        else {
            return false;
        };
        matches!(
            (original.mode(), modified.mode()),
            (Some(before), Some(after)) if before != after
        )
    }

    /// Whether both sides hold the same content, as their source declares.
    ///
    /// A presentation uses this to tell a rename or mode change that left the
    /// content alone from one that also edited it.
    ///
    /// The declared content identity is authoritative when both sides have
    /// one: two different identities are two different contents, even for
    /// sides whose bytes the source did not load, and equal identities are the
    /// same object. Without identities only *loaded* content can be compared;
    /// two [`Content::Unloaded`] descriptions with equal media, schema and size
    /// describe two things to load, not two equal byte strings, so they never
    /// count as unchanged.
    pub fn content_is_unchanged(&self) -> bool {
        let (Some(original), Some(modified)) = (self.original.version(), self.modified.version())
        else {
            return false;
        };
        match (original.identity(), modified.identity()) {
            (Some(before), Some(after)) => before == after,
            (None, None) => match (original.content(), modified.content()) {
                (Content::Text(before), Content::Text(after)) => before == after,
                (Content::Artifact(before), Content::Artifact(after)) => before == after,
                _ => false,
            },
            _ => false,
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
///
/// A serialized comparison that names one file identity twice is refused when
/// it is read: readers key marks, collapse and scroll by [`FileId`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "ComparisonFields")]
pub struct Comparison {
    id: ComparisonId,
    original: Snapshot,
    modified: Snapshot,
    files: Vec<ChangedFile>,
    files_note: Option<String>,
}

/// A [`Comparison`]'s fields as they are read, before they are checked.
#[derive(serde::Deserialize)]
struct ComparisonFields {
    id: ComparisonId,
    original: Snapshot,
    modified: Snapshot,
    files: Vec<ChangedFile>,
    files_note: Option<String>,
}

impl TryFrom<ComparisonFields> for Comparison {
    type Error = String;

    fn try_from(fields: ComparisonFields) -> Result<Self, Self::Error> {
        let mut seen = std::collections::HashSet::with_capacity(fields.files.len());
        if let Some(twice) = fields.files.iter().find(|file| !seen.insert(file.id())) {
            return Err(format!("changed file {} is listed twice", twice.id()));
        }
        Ok(Self {
            id: fields.id,
            original: fields.original,
            modified: fields.modified,
            files: fields.files,
            files_note: fields.files_note,
        })
    }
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
            files_note: None,
        }
    }

    /// Adds what the source says about how complete the file list is, in its
    /// own words (a forge that lists at most so many files says its list may
    /// have been cut off). It is shown beside the file count and changes
    /// nothing about the files.
    #[must_use]
    pub fn with_files_note(mut self, note: impl Into<String>) -> Self {
        self.files_note = Some(note.into());
        self
    }

    /// What the source said about the completeness of the file list, if
    /// anything.
    pub fn files_note(&self) -> Option<&str> {
        self.files_note.as_deref()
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

    /// Whether the source declared a mode for every side of every changed
    /// file, so a mode-only change would be identified and marks compare on
    /// mode. A source that declares none, or only some, leaves this false.
    pub fn modes_known(&self) -> bool {
        self.files.iter().all(ChangedFile::modes_known)
    }

    /// The same comparison with `replacement` in place of the file of its
    /// identity, in the same position; the comparison itself when it has none.
    pub fn with_file(&self, replacement: ChangedFile) -> Self {
        let mut files = self.files.clone();
        if let Some(slot) = files.iter_mut().find(|file| file.id() == replacement.id()) {
            *slot = replacement;
        }
        Self {
            id: self.id.clone(),
            original: self.original.clone(),
            modified: self.modified.clone(),
            files,
            files_note: self.files_note.clone(),
        }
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

    /// One side as a source that declares the file's mode and content
    /// identity supplies it.
    fn side(path: &str, content: Content, identity: &str, mode: &str) -> FileSide {
        FileSide::present_with(
            path,
            content,
            SideFacts::new().with_identity(identity).with_mode(mode),
        )
    }

    #[test]
    fn a_side_carries_the_mode_and_content_identity_its_source_declares() {
        let side = side("tool.sh", Content::text("#!/bin/sh\n"), "8d0f9a1", "100755");
        let version = side.version().expect("a present side");
        assert_eq!(version.mode(), Some("100755"));
        assert_eq!(version.identity(), Some("8d0f9a1"));
        assert_eq!(
            FileSide::present("tool.sh", Content::text("x")),
            FileSide::present_with("tool.sh", Content::text("x"), SideFacts::default()),
            "a source that declares no facts still supplies a plain side"
        );
    }

    #[test]
    fn a_file_with_two_paths_is_a_rename_rather_than_an_ordinary_edit() {
        let file = ChangedFile::new(
            FileId::new("journal.txt"),
            side("notes.txt", Content::text("alpha\n"), "blob-one", "100644"),
            side(
                "journal.txt",
                Content::text("alpha\n"),
                "blob-one",
                "100644",
            ),
        );
        assert_eq!(file.status(), FileStatus::Renamed);
        assert_eq!(
            file.original().version().expect("the parent path").path(),
            "notes.txt"
        );
        assert_eq!(file.path(), "journal.txt");
    }

    #[test]
    fn identical_content_with_a_different_mode_is_a_metadata_change() {
        let file = ChangedFile::new(
            FileId::new("tool.sh"),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100644",
            ),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100755",
            ),
        );
        assert_eq!(file.status(), FileStatus::ModeChanged);
    }

    #[test]
    fn a_mode_change_is_not_claimed_when_the_content_identity_differs() {
        let file = ChangedFile::new(
            FileId::new("image.bin"),
            side(
                "image.bin",
                Content::unloaded("application/octet-stream", "git/blob", 7),
                "blob-one",
                "100644",
            ),
            side(
                "image.bin",
                Content::unloaded("application/octet-stream", "git/blob", 7),
                "blob-two",
                "100755",
            ),
        );
        assert_eq!(
            file.status(),
            FileStatus::Modified,
            "two different blobs are an edit, not a mode-only change"
        );
    }

    #[test]
    fn a_mode_change_needs_two_declared_modes_that_differ_and_same_content() {
        // The same text and the same mode is not a metadata change.
        let same_mode = ChangedFile::new(
            FileId::new("tool.sh"),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100644",
            ),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100644",
            ),
        );
        assert_eq!(same_mode.status(), FileStatus::Modified);

        // Facts a source did not declare prove nothing: no declared mode on
        // either side is not a mode change.
        let no_modes = ChangedFile::new(
            FileId::new("tool.sh"),
            FileSide::present("tool.sh", Content::text("#!/bin/sh\n")),
            FileSide::present("tool.sh", Content::text("#!/bin/sh\n")),
        );
        assert_eq!(
            no_modes.status(),
            FileStatus::Modified,
            "with no declared modes there is no mode change to report"
        );

        // One side declaring a mode and the other not is still unproven.
        let one_mode = ChangedFile::new(
            FileId::new("tool.sh"),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100644",
            ),
            FileSide::present("tool.sh", Content::text("#!/bin/sh\n")),
        );
        assert_eq!(one_mode.status(), FileStatus::Modified);

        // Two declared, differing modes over the same text are a mode change.
        let differing = ChangedFile::new(
            FileId::new("tool.sh"),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100644",
            ),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100755",
            ),
        );
        assert_eq!(differing.status(), FileStatus::ModeChanged);
    }

    #[test]
    fn an_unloaded_placeholder_is_not_proof_that_the_content_is_unchanged() {
        // A source may describe both sides without loading either. Equal
        // media/schema/size says nothing about the bytes, so with different
        // declared identities this is an ordinary edit, not a mode change.
        let file = ChangedFile::new(
            FileId::new("image.bin"),
            side(
                "image.bin",
                Content::unloaded("application/octet-stream", "git/blob", 7),
                "blob-one",
                "100644",
            ),
            side(
                "image.bin",
                Content::unloaded("application/octet-stream", "git/blob", 7),
                "blob-two",
                "100755",
            ),
        );
        assert_eq!(file.status(), FileStatus::Modified);
    }

    #[test]
    fn unloaded_sides_without_identities_never_claim_unchanged_content() {
        let described = Content::unloaded("application/octet-stream", "git/blob", 7);
        let file = ChangedFile::new(
            FileId::new("image.bin"),
            FileSide::present_with(
                "image.bin",
                described.clone(),
                SideFacts::new().with_mode("100644"),
            ),
            FileSide::present_with("image.bin", described, SideFacts::new().with_mode("100755")),
        );
        assert_eq!(
            file.status(),
            FileStatus::Modified,
            "equal placeholders are not equal content, so no mode change is claimed"
        );
    }

    #[test]
    fn equal_known_content_with_differing_modes_is_a_mode_change_for_any_source() {
        // A source other than Git (an artifact source) supplies the same
        // loaded bytes and differing modes.
        let artifact = Content::artifact(
            "application/vnd.test.record",
            "test.record/1",
            [0x50u8, 0x52, 0x52, 0x31],
        );
        let file = ChangedFile::new(
            FileId::new("record.bin"),
            FileSide::present_with(
                "record.bin",
                artifact.clone(),
                SideFacts::new().with_mode("100644"),
            ),
            FileSide::present_with("record.bin", artifact, SideFacts::new().with_mode("100755")),
        );
        assert_eq!(file.status(), FileStatus::ModeChanged);

        // Different loaded bytes with differing modes are an edit.
        let edited = ChangedFile::new(
            FileId::new("record.bin"),
            FileSide::present_with(
                "record.bin",
                Content::artifact("application/vnd.test.record", "test.record/1", [1u8, 2]),
                SideFacts::new().with_mode("100644"),
            ),
            FileSide::present_with(
                "record.bin",
                Content::artifact("application/vnd.test.record", "test.record/1", [1u8, 3]),
                SideFacts::new().with_mode("100755"),
            ),
        );
        assert_eq!(edited.status(), FileStatus::Modified);
    }

    #[test]
    fn a_single_declared_identity_does_not_prove_unchanged_content() {
        let file = ChangedFile::new(
            FileId::new("tool.sh"),
            side(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                "blob-one",
                "100644",
            ),
            FileSide::present_with(
                "tool.sh",
                Content::text("#!/bin/sh\n"),
                SideFacts::new().with_mode("100755"),
            ),
        );
        assert_eq!(
            file.status(),
            FileStatus::Modified,
            "one side's identity cannot be compared with an undeclared one"
        );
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
