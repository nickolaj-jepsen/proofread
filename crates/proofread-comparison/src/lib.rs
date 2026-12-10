//! Proofread's comparison contracts: explicit comparison sides, the changed
//! files inside them, a branch comparison of two pinned revisions, and the tool
//! that prepares a presentation.
//!
//! This crate is the foundation the built-in text diff compiles against. It
//! depends on neither GPUI nor a Git library: content is either text or opaque
//! artifact bytes with the media type and schema their source declares, and a
//! [`ComparisonTool`] turns that data into a presentation. Nothing here reads a
//! repository, index, or file path to obtain content, so another source can
//! supply the same shapes without going through Git.
//!
//! Identities are explicit and domain-derived: a [`ComparisonId`] identifies an
//! original/modified snapshot pair, a [`SnapshotId`] one side of it, and a
//! [`FileId`] a changed file. They are stable values rather than list
//! positions, so selection and navigation survive reordering and
//! re-rendering. Review-scoped identities live with the review model instead.

pub mod base64;
mod bound;
mod branch;
mod comparison;
mod id;
mod mode;
mod revision;
mod shape;
mod side;
mod tool;
mod wire;

pub use bound::{MAX_ARTIFACT_SIDE_BYTES, MAX_TEXT_SIDE_BYTES};
pub use branch::{BranchCommit, BranchComparison, PinnedRevision};
pub use comparison::{
    ArtifactContent, ChangedFile, Comparison, Content, FileSide, FileStatus, FileVersion,
    ReadLater, SideFacts, Snapshot, UnloadedContent,
};
pub use id::{ComparisonId, FileId, SnapshotId};
pub use mode::BranchComparisonMode;
pub use revision::short_revision;
pub use shape::{ReviewFacts, ReviewPreset, ReviewShape};
pub use side::Side;
pub use tool::{
    ChangedLines, ComparisonTool, ComparisonTools, LineSpan, PreparedComparison, PreparedFile,
};
