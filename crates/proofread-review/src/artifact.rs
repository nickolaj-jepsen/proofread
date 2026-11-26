//! The bounded plain-data artifact a comparison tool may compute on.
//!
//! A specialized tool receives both versions of one changed artifact, not a
//! unified text patch and not a path it may open. This module is the review
//! side of that contract: it carries the explicitly selected artifact from an
//! approved [`Comparison`] as opaque bytes with the media type and schema the
//! source declares, and refuses a selection it cannot carry with a named
//! reason instead of substituting another file.
//!
//! The contract is versioned. The version belongs to the request/result pair a
//! host and a tool exchange, so a tool loaded later cannot be fed a shape it
//! does not understand.

use crate::comparison::{ChangedFile, Comparison, Content, FileVersion};
use crate::id::{ComparisonId, FileId, SnapshotId};

/// The version of the artifact request/result contract.
///
/// Bumped when either side of the exchange changes shape. A tool that does not
/// recognise the version refuses the request rather than guessing.
///
/// Version 2 spells each side's bytes as a canonical base64 string with an
/// explicit `encoding`, instead of one plain number per byte: the script
/// runtime marshals a callback's arguments value by value, so a byte array spent
/// the whole envelope on the first few kilobytes.
pub const ARTIFACT_CONTRACT_VERSION: u32 = 2;

/// The most bytes one artifact side may carry.
///
/// The bound keeps a request a known, small cost: the proof is for a synthetic
/// artifact, not for whole binaries or media. A side over the bound is refused
/// rather than silently truncated.
///
/// This is the bound the boundary enforces on decoded content, in both
/// directions. Content crosses the script runtime as a canonical base64 string
/// (`proofread-extensions`'s `wire` module), so the encoded form is checked
/// against this bound before anything is allocated or decoded; the runtime's own
/// per-value limits then apply to the encoded text, which spends them on one
/// string rather than one node per byte.
pub const MAX_ARTIFACT_SIDE_BYTES: usize = 64 * 1024;

/// One side of the selected artifact, as plain data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactSide {
    media_type: String,
    schema: String,
    bytes: Vec<u8>,
}

impl ArtifactSide {
    fn from_content(content: &Content) -> Self {
        Self {
            media_type: content.media_type().to_owned(),
            schema: content.schema().to_owned(),
            bytes: content.bytes().to_vec(),
        }
    }

    /// The media type the supplying source declares.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    /// The schema the supplying source declares.
    pub fn schema(&self) -> &str {
        &self.schema
    }

    /// The approved bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Both versions of one explicitly selected changed artifact.
///
/// The artifact is identified by stable review identities and by its own path,
/// never by a list position or by whichever file happened to qualify first. A
/// selection that cannot be carried has an [`ArtifactProblem`] instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactInput {
    contract: u32,
    comparison: ComparisonId,
    original_snapshot: SnapshotId,
    modified_snapshot: SnapshotId,
    file: FileId,
    path: String,
    original: ArtifactSide,
    modified: ArtifactSide,
}

impl ArtifactInput {
    /// Carries `file` from `comparison`, or names why it cannot.
    ///
    /// Only a file present on both sides, within [`MAX_ARTIFACT_SIDE_BYTES`]
    /// per side, is eligible. The caller names the file; this function never
    /// substitutes another one.
    pub fn for_file(comparison: &Comparison, file: &FileId) -> Result<Self, ArtifactProblem> {
        let Some(changed) = comparison.file(file) else {
            return Err(ArtifactProblem::new(format!(
                "The selected file `{}` is not part of this comparison.",
                file.as_str()
            )));
        };
        Self::from_file(comparison, changed)
    }

    fn from_file(comparison: &Comparison, file: &ChangedFile) -> Result<Self, ArtifactProblem> {
        let path = file.path().to_owned();
        let Some(original) = file.original().version() else {
            return Err(ArtifactProblem::new(format!(
                "{path}: this comparison has no original side, so there is nothing to compare."
            )));
        };
        let Some(modified) = file.modified().version() else {
            return Err(ArtifactProblem::new(format!(
                "{path}: this comparison has no modified side, so there is nothing to compare."
            )));
        };
        ensure_bound(&path, "original", original)?;
        ensure_bound(&path, "modified", modified)?;
        Ok(Self {
            contract: ARTIFACT_CONTRACT_VERSION,
            comparison: comparison.id().clone(),
            original_snapshot: comparison.original().id().clone(),
            modified_snapshot: comparison.modified().id().clone(),
            file: file.id().clone(),
            path,
            original: ArtifactSide::from_content(original.content()),
            modified: ArtifactSide::from_content(modified.content()),
        })
    }

    /// The contract version this request was built for.
    pub fn contract(&self) -> u32 {
        self.contract
    }

    /// The comparison the artifact belongs to.
    pub fn comparison(&self) -> &ComparisonId {
        &self.comparison
    }

    /// The original snapshot the artifact came from.
    pub fn original_snapshot(&self) -> &SnapshotId {
        &self.original_snapshot
    }

    /// The modified snapshot the artifact came from.
    pub fn modified_snapshot(&self) -> &SnapshotId {
        &self.modified_snapshot
    }

    /// The stable identity of the changed file.
    pub fn file(&self) -> &FileId {
        &self.file
    }

    /// The path shown for the changed file.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The original side's declared identity and bytes.
    pub fn original(&self) -> &ArtifactSide {
        &self.original
    }

    /// The modified side's declared identity and bytes.
    pub fn modified(&self) -> &ArtifactSide {
        &self.modified
    }
}

/// Why one explicitly selected artifact cannot cross the boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactProblem {
    summary: String,
}

impl ArtifactProblem {
    fn new(summary: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
        }
    }

    /// The one-line reason shown near the comparison.
    pub fn summary(&self) -> &str {
        &self.summary
    }
}

fn ensure_bound(path: &str, side: &str, version: &FileVersion) -> Result<(), ArtifactProblem> {
    if let Some(unloaded) = version.content().as_unloaded() {
        let size = unloaded.size().map_or_else(
            || "size not reported".to_owned(),
            |size| format!("{size} bytes"),
        );
        return Err(ArtifactProblem::new(format!(
            "{path}: the {side} side was not loaded ({} ({}, {size})); this boundary \
             carries content the source actually supplied.",
            unloaded.media_type(),
            unloaded.schema()
        )));
    }
    let len = version.content().bytes().len();
    if len > MAX_ARTIFACT_SIDE_BYTES {
        return Err(ArtifactProblem::new(format!(
            "{path}: the {side} side is {len} bytes; this boundary carries at most \
             {MAX_ARTIFACT_SIDE_BYTES} bytes per side."
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparison::{ChangedFile, Comparison, Content, FileSide, Snapshot};

    fn comparison(files: impl IntoIterator<Item = ChangedFile>) -> Comparison {
        Comparison::new(
            ComparisonId::new("test/comparison"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            files,
        )
    }

    fn present(path: &str, text: &str) -> FileSide {
        FileSide::present(path, Content::text(text))
    }

    #[test]
    fn the_explicitly_selected_artifact_is_carried_with_both_sides_and_identity() {
        let id = FileId::new("notes.txt");
        let input = ArtifactInput::for_file(
            &comparison([ChangedFile::new(
                id.clone(),
                present("notes.txt", "alpha\nbeta\n"),
                present("notes.txt", "alpha\nBETA\n"),
            )]),
            &id,
        )
        .expect("a text file present on both sides is supported");

        assert_eq!(input.contract(), ARTIFACT_CONTRACT_VERSION);
        assert_eq!(input.file(), &id);
        assert_eq!(input.path(), "notes.txt");
        assert_eq!(input.original().media_type(), Content::TEXT_MEDIA_TYPE);
        assert_eq!(input.original().schema(), Content::TEXT_SCHEMA);
        assert_eq!(input.original().bytes(), b"alpha\nbeta\n");
        assert_eq!(input.modified().bytes(), b"alpha\nBETA\n");
    }

    #[test]
    fn an_explicit_artifact_carries_its_declared_media_schema_and_opaque_bytes() {
        let id = FileId::new("review.record");
        let bytes = [0x50, 0x52, 0x52, 0x31, 0x00, 0x01];
        let input = ArtifactInput::for_file(
            &comparison([ChangedFile::new(
                id.clone(),
                FileSide::present(
                    "review.record",
                    Content::artifact("application/vnd.test.record", "test.record/1", bytes),
                ),
                FileSide::present(
                    "review.record",
                    Content::artifact("application/vnd.test.record", "test.record/1", bytes),
                ),
            )]),
            &id,
        )
        .expect("a bounded artifact is carried");

        assert_eq!(input.original().media_type(), "application/vnd.test.record");
        assert_eq!(input.original().schema(), "test.record/1");
        assert_eq!(input.original().bytes(), &bytes);
    }

    #[test]
    fn a_selection_without_one_side_is_refused_instead_of_substituting_another_file() {
        let selected = FileId::new("added.txt");
        let comparison = comparison([
            ChangedFile::new(
                FileId::new("paired.txt"),
                present("paired.txt", "old"),
                present("paired.txt", "new"),
            ),
            ChangedFile::new(
                selected.clone(),
                FileSide::Missing,
                present("added.txt", "new"),
            ),
        ]);
        let problem = ArtifactInput::for_file(&comparison, &selected)
            .expect_err("an added file cannot be compared");
        assert!(
            problem.summary().contains("added.txt")
                && problem.summary().contains("no original side"),
            "the refusal names the selected file: {}",
            problem.summary()
        );
    }

    #[test]
    fn a_selection_not_in_the_comparison_is_refused() {
        let problem = ArtifactInput::for_file(
            &comparison([ChangedFile::new(
                FileId::new("notes.txt"),
                present("notes.txt", "old"),
                present("notes.txt", "new"),
            )]),
            &FileId::new("other.txt"),
        )
        .expect_err("an unrelated file is not a selection");
        assert!(problem.summary().contains("other.txt"));
    }

    #[test]
    fn a_side_over_the_bound_is_refused_rather_than_truncated() {
        let oversized = "x".repeat(MAX_ARTIFACT_SIDE_BYTES + 1);
        let problem = ArtifactInput::for_file(
            &comparison([ChangedFile::new(
                FileId::new("large.txt"),
                present("large.txt", &oversized),
                present("large.txt", "small"),
            )]),
            &FileId::new("large.txt"),
        )
        .expect_err("an oversized side is refused");
        assert!(
            problem.summary().contains("original side") && problem.summary().contains("bytes"),
            "the refusal states the bound: {}",
            problem.summary()
        );
    }
}
