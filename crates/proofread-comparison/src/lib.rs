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
    CONTEXT_LINES, ChangedLines, ComparisonTool, ComparisonTools, LineSpan, MovedLines,
    PreparedComparison, PreparedFile, Reach,
};
