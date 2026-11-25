//! The bounded plain-data artifact a comparison tool may compute on.
//!
//! A specialized tool receives both versions of one changed artifact, not a
//! unified text patch and not a path it may open. This module is the review
//! side of that contract: it selects the artifact from an approved
//! [`Comparison`] and carries the two contents as plain text, with a hard size
//! bound so a plugin request has a known cost.
//!
//! The contract is versioned. The version belongs to the request/result pair a
//! host and a tool exchange, so a tool loaded later cannot be fed a shape it
//! does not understand.

use crate::comparison::{ChangedFile, Comparison};
use crate::id::{ComparisonId, FileId, SnapshotId};

/// The version of the artifact request/result contract.
///
/// Bumped when either side of the exchange changes shape. A tool that does not
/// recognise the version refuses the request rather than guessing.
pub const ARTIFACT_CONTRACT_VERSION: u32 = 1;

/// The most bytes one artifact side may carry.
///
/// The bound keeps a request a known, small cost: the proof is for a synthetic
/// artifact, not for whole binaries. A comparison whose facing artifact is
/// larger is not supported by this contract rather than silently truncated.
pub const MAX_ARTIFACT_SIDE_BYTES: usize = 64 * 1024;

/// Both versions of one changed artifact, as the explicit input to a tool.
///
/// Every side is text this contract can carry; a side that is missing, is not
/// text, or exceeds [`MAX_ARTIFACT_SIDE_BYTES`] makes the comparison
/// unsupported by this contract. The artifact is identified by stable review
/// identities and by the file's own path, never by a list position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactInput {
    contract: u32,
    comparison: ComparisonId,
    original_snapshot: SnapshotId,
    modified_snapshot: SnapshotId,
    file: FileId,
    path: String,
    original: String,
    modified: String,
}

impl ArtifactInput {
    /// Selects the first artifact of `comparison` this contract can carry.
    ///
    /// Only a file present on both sides with text content within the bound is
    /// eligible: an added or deleted file has no pair to compare, and this
    /// proof does not invent one. Files are considered in the comparison's own
    /// order, so the choice is deterministic.
    pub fn from_comparison(comparison: &Comparison) -> Option<Self> {
        comparison
            .files()
            .iter()
            .find_map(|file| Self::from_file(comparison, file))
    }

    fn from_file(comparison: &Comparison, file: &ChangedFile) -> Option<Self> {
        let original = file.original().version()?;
        let modified = file.modified().version()?;
        let original_text = original.content().as_text()?;
        let modified_text = modified.content().as_text()?;
        if original_text.len() > MAX_ARTIFACT_SIDE_BYTES
            || modified_text.len() > MAX_ARTIFACT_SIDE_BYTES
        {
            return None;
        }
        Some(Self {
            contract: ARTIFACT_CONTRACT_VERSION,
            comparison: comparison.id().clone(),
            original_snapshot: comparison.original().id().clone(),
            modified_snapshot: comparison.modified().id().clone(),
            file: file.id().clone(),
            path: file.path().to_owned(),
            original: original_text.to_owned(),
            modified: modified_text.to_owned(),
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

    /// The original side's text.
    pub fn original(&self) -> &str {
        &self.original
    }

    /// The modified side's text.
    pub fn modified(&self) -> &str {
        &self.modified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparison::{Comparison, Content, FileSide, Snapshot};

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
    fn the_first_pair_present_artifact_is_carried_with_both_sides() {
        let id = FileId::new("notes.txt");
        let input = ArtifactInput::from_comparison(&comparison([ChangedFile::new(
            id.clone(),
            present("notes.txt", "alpha\nbeta\n"),
            present("notes.txt", "alpha\nBETA\n"),
        )]))
        .expect("a text file present on both sides is supported");

        assert_eq!(input.contract(), ARTIFACT_CONTRACT_VERSION);
        assert_eq!(input.file(), &id);
        assert_eq!(input.path(), "notes.txt");
        assert_eq!(input.original(), "alpha\nbeta\n");
        assert_eq!(input.modified(), "alpha\nBETA\n");
    }

    #[test]
    fn an_artifact_with_a_missing_side_is_not_carried() {
        let input = ArtifactInput::from_comparison(&comparison([
            ChangedFile::new(
                FileId::new("added.txt"),
                FileSide::Missing,
                present("added.txt", "new"),
            ),
            ChangedFile::new(
                FileId::new("paired.txt"),
                present("paired.txt", "old"),
                present("paired.txt", "new"),
            ),
        ]))
        .expect("the paired file is eligible");

        assert_eq!(input.path(), "paired.txt");
    }

    #[test]
    fn an_artifact_over_the_bound_is_not_carried() {
        let oversized = "x".repeat(MAX_ARTIFACT_SIDE_BYTES + 1);
        assert!(
            ArtifactInput::from_comparison(&comparison([ChangedFile::new(
                FileId::new("large.txt"),
                present("large.txt", &oversized),
                present("large.txt", "small"),
            )]))
            .is_none(),
            "an oversized side is not silently truncated"
        );
    }

    #[test]
    fn a_comparison_without_an_eligible_artifact_is_unsupported() {
        assert!(
            ArtifactInput::from_comparison(&comparison([ChangedFile::new(
                FileId::new("added.txt"),
                FileSide::Missing,
                present("added.txt", "new"),
            )]))
            .is_none()
        );
    }
}
