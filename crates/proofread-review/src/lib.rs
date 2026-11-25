//! Proofread's review contracts: explicit comparisons, snapshots, and files.
//!
//! This crate is the boundary between review data and its presentation. It
//! depends on neither GPUI nor a Git library: a source supplies approved
//! content, and a [`ComparisonTool`] turns that data into a presentation. The
//! model never reads a repository, index, or file path to obtain content, so
//! another comparison source can supply the same shapes without going through
//! Git.
//!
//! Identities are explicit and domain-derived: a [`ReviewSourceId`] identifies
//! where a review came from, a [`ComparisonId`] an original/modified snapshot
//! pair, a [`SnapshotId`] one side of it, and a [`FileId`] a changed file. They
//! are stable values rather than list positions, so selection and navigation
//! survive reordering and re-rendering.

mod artifact;
mod comparison;
mod id;
mod source;
mod tool;

pub use artifact::{ARTIFACT_CONTRACT_VERSION, ArtifactInput, MAX_ARTIFACT_SIDE_BYTES};
pub use comparison::{
    ChangedFile, Comparison, Content, FileSide, FileStatus, FileVersion, Snapshot,
};
pub use id::{ComparisonId, FileId, ReviewSourceId, SnapshotId};
pub use source::{ReviewSource, SourceProvenance};
pub use tool::{
    ChangedLines, ComparisonTool, ComparisonTools, LineSpan, PreparedComparison, PreparedFile,
};
