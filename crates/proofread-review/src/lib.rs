//! Proofread's review contracts: explicit comparisons, snapshots, and files.
//!
//! Comparison values and the tool contract are owned by `proofread-comparison`
//! and re-exported here, so review callers keep one import path. This crate is
//! the boundary between review data and its presentation. It depends on neither
//! GPUI nor a Git library: a source supplies approved
//! content, and a [`ComparisonTool`] turns that data into a presentation. The
//! model never reads a repository, index, or file path to obtain content, so
//! another comparison source can supply the same shapes without going through
//! Git. Content is either text or opaque artifact bytes with the media type and
//! schema their source declares; a specialized tool can carry both sides of an
//! explicitly selected artifact through [`ArtifactInput`] without the review
//! layer interpreting the bytes.
//!
//! Identities are explicit and domain-derived: a [`ReviewSourceId`] identifies
//! where a review came from, a [`ComparisonId`] an original/modified snapshot
//! pair, a [`SnapshotId`] one side of it, and a [`FileId`] a changed file. They
//! are stable values rather than list positions, so selection and navigation
//! survive reordering and re-rendering.

mod artifact;
mod branch;
mod carry;
mod coverage;
mod draft;
mod group;
mod handoff;
mod id;
mod review;
mod run;
mod source;
mod submission;
mod thread;

pub use artifact::{
    ARTIFACT_CONTRACT_VERSION, ArtifactInput, ArtifactProblem, ArtifactSide,
    MAX_ARTIFACT_SIDE_BYTES,
};
pub use branch::{BranchCommit, BranchComparison, BranchComparisonMode, PinnedRevision};
pub use carry::{Carried, CarriedPlace, CarryReport, Shown, UnmatchedReason, carry};
pub use coverage::{
    ChangeIdentity, CoverageError, CoverageMode, CoverageSource, Difference, FileCoverage, Hold,
    MAX_HOLDS, MAX_MARKS, ReviewCoverage, Reviewed, SideIdentity, SourceCount,
};
pub use draft::{
    ComparisonContext, ComposerPlace, Delivered, Delivery, Destination, DraftError, FileContext,
    Finding, FindingOrigin, FindingTarget, Inclusion, LineContext, MAX_FINDING_CHARS, MAX_FINDINGS,
    MAX_KEY_CHARS, MAX_SUMMARY_CHARS, MAX_UNSAVED_PLACES, ReviewDraft, Side,
};
pub use group::{
    GroupMember, GroupReference, REVIEW_GROUP_CONTRACT_VERSION, ReviewGroup, ReviewGroups,
};
pub use handoff::{
    HANDOFF_CONTRACT_VERSION, HandoffComparison, HandoffFinding, HandoffPlace, HandoffProblem,
    HandoffRemote, HandoffRepository, HandoffRequest, HandoffRevisions, HandoffSnippet,
    HandoffStanding, MAX_HANDOFF_FINDINGS, MAX_HANDOFF_TEXT_BYTES, handoff_finding,
};
pub use id::{
    ComparisonId, DraftId, FileId, FindingId, GroupId, ReviewId, ReviewKey, ReviewSourceId,
    SnapshotId,
};
pub use proofread_comparison::{
    ArtifactContent, ChangedFile, Comparison, Content, FileSide, FileStatus, FileVersion,
    ReadLater, SideFacts, Snapshot, UnloadedContent,
};
pub use proofread_comparison::{
    ChangedLines, ComparisonTool, ComparisonTools, LineSpan, PreparedComparison, PreparedFile,
};
pub use review::{Review, ReviewMetadata, ReviewRevision, ReviewSet};
pub use run::{
    MAX_DETAILED_RUNS, MAX_RUN_EFFECTS, MAX_RUN_REVISIONS, MAX_RUN_TEXT, MAX_RUNS, MAX_UNDO_LINES,
    RunEffect, RunOutcome, RunRecord, RunUndone,
};
pub use source::{ReviewSource, SourceProvenance};
pub use submission::{
    MAX_SUBMISSION_FINDINGS, MAX_SUBMISSION_TEXT_BYTES, Submission, SubmissionProblem,
    SubmittedFinding, SubmittedPlace, Verdict,
};
pub use thread::{
    ConversationItem, ConversationKind, LineAnchor, MAX_CONVERSATION, MAX_THREAD_COMMENTS,
    MAX_THREADS, Placement, SharedThread, ThreadComment, ThreadId, ThreadLocation, ThreadSet,
    Truncation,
};
