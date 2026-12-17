use std::sync::Arc;

use crate::id::{ComparisonId, FileId, SnapshotId};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Snapshot {
    id: SnapshotId,
    label: String,
}

impl Snapshot {
    pub fn new(id: SnapshotId, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
        }
    }

    pub fn id(&self) -> &SnapshotId {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtifactContent {
    media_type: Arc<str>,
    schema: Arc<str>,
    #[serde(with = "crate::wire::artifact_bytes")]
    bytes: Arc<[u8]>,
}

impl ArtifactContent {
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

    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    pub fn schema(&self) -> &str {
        &self.schema
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnloadedContent {
    media_type: Arc<str>,
    schema: Arc<str>,
    size: Option<u64>,
    later: Option<ReadLater>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadLater {
    path: Arc<str>,
    accept: Option<Arc<str>>,
}

impl ReadLater {
    pub fn new(path: impl Into<Arc<str>>, accept: Option<Arc<str>>) -> Self {
        Self {
            path: path.into(),
            accept,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn accept(&self) -> Option<&str> {
        self.accept.as_deref()
    }
}

impl UnloadedContent {
    pub fn new(media_type: impl Into<Arc<str>>, schema: impl Into<Arc<str>>, size: u64) -> Self {
        Self {
            media_type: media_type.into(),
            schema: schema.into(),
            size: Some(size),
            later: None,
        }
    }

    pub fn unknown_size(media_type: impl Into<Arc<str>>, schema: impl Into<Arc<str>>) -> Self {
        Self {
            media_type: media_type.into(),
            schema: schema.into(),
            size: None,
            later: None,
        }
    }

    pub fn read_later(mut self, later: ReadLater) -> Self {
        self.later = Some(later);
        self
    }

    pub fn later(&self) -> Option<&ReadLater> {
        self.later.as_ref()
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    pub fn schema(&self) -> &str {
        &self.schema
    }

    pub fn size(&self) -> Option<u64> {
        self.size
    }
}

/// The set is closed: the review layer derives its content identities from
/// every variant, so adding one is a deliberate workspace-wide change rather
/// than an additive one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Content {
    Text(#[serde(deserialize_with = "crate::wire::bounded_text")] Arc<str>),
    Artifact(ArtifactContent),
    Unloaded(UnloadedContent),
}

impl Content {
    pub const TEXT_MEDIA_TYPE: &'static str = "text/plain";

    pub const TEXT_SCHEMA: &'static str = "text/plain";

    pub fn text(text: impl Into<Arc<str>>) -> Self {
        Self::Text(text.into())
    }

    pub fn artifact(
        media_type: impl Into<Arc<str>>,
        schema: impl Into<Arc<str>>,
        bytes: impl Into<Arc<[u8]>>,
    ) -> Self {
        Self::Artifact(ArtifactContent::new(media_type, schema, bytes))
    }

    pub fn unloaded(
        media_type: impl Into<Arc<str>>,
        schema: impl Into<Arc<str>>,
        size: u64,
    ) -> Self {
        Self::Unloaded(UnloadedContent::new(media_type, schema, size))
    }

    pub fn unloaded_to_read_later(later: ReadLater) -> Self {
        Self::Unloaded(
            UnloadedContent::unknown_size(Self::TEXT_MEDIA_TYPE, Self::TEXT_SCHEMA)
                .read_later(later),
        )
    }

    pub fn unloaded_unknown_size(
        media_type: impl Into<Arc<str>>,
        schema: impl Into<Arc<str>>,
    ) -> Self {
        Self::Unloaded(UnloadedContent::unknown_size(media_type, schema))
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Artifact(_) | Self::Unloaded(_) => None,
        }
    }

    pub fn as_artifact(&self) -> Option<&ArtifactContent> {
        match self {
            Self::Text(_) | Self::Unloaded(_) => None,
            Self::Artifact(artifact) => Some(artifact),
        }
    }

    pub fn as_unloaded(&self) -> Option<&UnloadedContent> {
        match self {
            Self::Unloaded(unloaded) => Some(unloaded),
            Self::Text(_) | Self::Artifact(_) => None,
        }
    }

    pub fn media_type(&self) -> &str {
        match self {
            Self::Text(_) => Self::TEXT_MEDIA_TYPE,
            Self::Artifact(artifact) => artifact.media_type(),
            Self::Unloaded(unloaded) => unloaded.media_type(),
        }
    }

    pub fn schema(&self) -> &str {
        match self {
            Self::Text(_) => Self::TEXT_SCHEMA,
            Self::Artifact(artifact) => artifact.schema(),
            Self::Unloaded(unloaded) => unloaded.schema(),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Artifact(artifact) => artifact.bytes(),
            Self::Unloaded(_) => &[],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SideFacts {
    identity: Option<Arc<str>>,
    mode: Option<Arc<str>>,
}

impl SideFacts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_identity(mut self, identity: impl Into<Arc<str>>) -> Self {
        self.identity = Some(identity.into());
        self
    }

    pub fn with_mode(mut self, mode: impl Into<Arc<str>>) -> Self {
        self.mode = Some(mode.into());
        self
    }

    pub fn identity(&self) -> Option<&str> {
        self.identity.as_deref()
    }

    pub fn mode(&self) -> Option<&str> {
        self.mode.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileVersion {
    path: String,
    content: Content,
    facts: SideFacts,
}

impl FileVersion {
    pub fn new(path: impl Into<String>, content: Content) -> Self {
        Self {
            path: path.into(),
            content,
            facts: SideFacts::new(),
        }
    }

    pub fn with_facts(path: impl Into<String>, content: Content, facts: SideFacts) -> Self {
        Self {
            path: path.into(),
            content,
            facts,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    pub fn identity(&self) -> Option<&str> {
        self.facts.identity()
    }

    pub fn mode(&self) -> Option<&str> {
        self.facts.mode()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum FileSide {
    Missing,
    Present(FileVersion),
}

impl FileSide {
    pub fn present(path: impl Into<String>, content: Content) -> Self {
        Self::Present(FileVersion::new(path, content))
    }

    pub fn present_with(path: impl Into<String>, content: Content, facts: SideFacts) -> Self {
        Self::Present(FileVersion::with_facts(path, content, facts))
    }

    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    pub fn version(&self) -> Option<&FileVersion> {
        match self {
            Self::Missing => None,
            Self::Present(version) => Some(version),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    ModeChanged,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "ChangedFileFields")]
pub struct ChangedFile {
    id: FileId,
    original: FileSide,
    modified: FileSide,
}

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

    pub fn id(&self) -> &FileId {
        &self.id
    }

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

    pub fn original(&self) -> &FileSide {
        &self.original
    }

    pub fn modified(&self) -> &FileSide {
        &self.modified
    }

    pub fn status(&self) -> FileStatus {
        match (self.original.version(), self.modified.version()) {
            (None, Some(_)) => FileStatus::Added,
            (Some(_), None) => FileStatus::Deleted,
            (Some(original), Some(modified)) => {
                if original.path() != modified.path() {
                    FileStatus::Renamed
                } else if self.modes_differ() && self.content_is_unchanged() {
                    FileStatus::ModeChanged
                } else {
                    FileStatus::Modified
                }
            }
            (None, None) => FileStatus::Modified,
        }
    }

    pub fn modes_known(&self) -> bool {
        [&self.original, &self.modified]
            .into_iter()
            .filter_map(FileSide::version)
            .all(|version| version.mode().is_some())
    }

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

    /// Without identities only *loaded* content can be compared;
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

    pub fn path(&self) -> &str {
        self.modified
            .version()
            .or_else(|| self.original.version())
            .map_or("", FileVersion::path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "ComparisonFields")]
pub struct Comparison {
    id: ComparisonId,
    original: Snapshot,
    modified: Snapshot,
    files: Vec<ChangedFile>,
    files_note: Option<String>,
}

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

    #[must_use]
    pub fn with_files_note(mut self, note: impl Into<String>) -> Self {
        self.files_note = Some(note.into());
        self
    }

    pub fn files_note(&self) -> Option<&str> {
        self.files_note.as_deref()
    }

    pub fn id(&self) -> &ComparisonId {
        &self.id
    }

    pub fn original(&self) -> &Snapshot {
        &self.original
    }

    pub fn modified(&self) -> &Snapshot {
        &self.modified
    }

    pub fn files(&self) -> &[ChangedFile] {
        &self.files
    }

    pub fn modes_known(&self) -> bool {
        self.files.iter().all(ChangedFile::modes_known)
    }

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
