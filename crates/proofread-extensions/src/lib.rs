mod action;
mod action_surface;
mod analyzer;
mod analyzer_surface;
mod approvals;
mod authority;
mod blocking;
mod bridge;
mod directories;
mod failure;
mod filter;
mod filter_surface;
mod forge;
mod forge_surface;
mod group;
mod group_surface;
mod handoff;
mod handoff_surface;
mod host;
mod orphans;
mod removal;
mod request;
mod secret_files;
mod secrets;
mod settings;
mod slot;
mod sources;
mod surface;
mod unseen;
mod viewer;

pub use action::{
    ACTION_COMPONENT, ACTION_CONTRACT_VERSION, ACTION_EFFECTS, ACTION_HOST_FUNCTION,
    ACTION_REQUEST_SCHEMA, ACTION_RESULT_SCHEMA, ActionEffect, ActionState, ActionSubject,
    FindingAction, MAX_ACTION_TITLE, MAX_COPY_BYTES, MAX_SUGGESTION_CHARS,
};
pub use analyzer::{
    ANALYZER_COMPONENT, ANALYZER_CONTRACT_VERSION, ANALYZER_HOST_FUNCTION, ANALYZER_REQUEST_SCHEMA,
    ANALYZER_RESULT_SCHEMA, AnalysisEnd, AnalysisOutcome, AnalysisSubject, Analyzer,
    AnalyzerResult, ContributedFinding, MAX_REFUSAL_NOTES, MAX_REQUEST_BYTES, MAX_REQUEST_FILES,
    MAX_RESULT_FINDINGS, MAX_RESULT_MARKS, MAX_RESULT_WITHDRAWALS, MAX_REVISIONS_PER_RUN,
    MAX_SIDE_BYTES, MAX_TEXT_CHARS,
};
pub use authority::Request;
pub use bridge::{
    ComparisonResultRow, ComparisonToolContribution, ComparisonToolSelection,
    PluginComparisonError, PluginComparisonResult,
};
pub use directories::{Kind as DirectoryKind, Platform, app_directory, current_app_directory};
pub use filter::{
    FILTER_COMPONENT, FILTER_CONTRACT_VERSION, FILTER_HOST_FUNCTION, FILTER_REQUEST_SCHEMA,
    FILTER_RESULT_SCHEMA, FileFilter, FilterState, FilterSubject, MAX_FILTER_FILES,
    MAX_FILTER_TEXT, MAX_FILTER_TITLE,
};
pub use forge::{
    AccessPage, AccountCheck, AccountNews, AccountNote, ActProblem, BranchPull, BranchPullRead,
    CommitList, ForgeAccount, ForgeAct, ForgeBranchPull, ForgeCapability, ForgeCommit,
    ForgeCommits, ForgeFailure, ForgeFailureKind, ForgeProviderContribution, ForgeRevisions,
    ForgeSubmission, ForgeThreads, ForgeUpdate, ForgeWaiting, ForgeWrite, MAX_COMMITS, MAX_WAITING,
    PreparedReply, PreparedSubmission, ReactionChoice, ReplyRefusal, ReviewMoved, RevisionCheck,
    SentFinding, SentReview, SubmissionAttempt, SubmitRefusal, WaitingList, WaitingRead,
    WaitingReview, WrittenComment,
};
pub use group::{
    GROUPING_COMPONENT, GROUPING_HOST_FUNCTION, GroupingProviderContribution, GroupingState,
    PluginGroupError,
};
pub use handoff::{
    HANDOFF_COMPONENT, HANDOFF_DOCUMENT_SCHEMA, HANDOFF_HOST_FUNCTION, HANDOFF_REQUEST_SCHEMA,
    HandoffDocument, HandoffFormat, HandoffState, MAX_DOCUMENT_BYTES, MAX_FILE_NAME_CHARS,
    safe_file_name,
};
pub use host::{
    ANALYSIS_TIMEOUT, DiscoveryProblem, ExtensionHost, ForgeSignIn, HOST_MODULE_DECLARATIONS,
    LoadFailure, PluginApproval, PluginEntry, PluginOrigin, PluginStatus, PluginTerms, Removed,
    Sending, SettingSource, SubmissionJournal,
};
pub use orphans::{OrphanLook, OrphanedSecrets};
pub use proofread_forge_transport::accounts::{
    AccountRecord, KeptAccount, Limit, LimitedRequest, Standing,
};
pub use removal::{PluginFolder, Removal};
pub use secrets::{SecretFile, SecretStanding};
pub use settings::SettingValues;
pub use slot::{PluginCommand, PluginSlot};
pub use sources::ExtensionSources;
pub use unseen::UnseenChecks;
pub use viewer::{FileViewer, VIEWER_HOST_FUNCTION};

use gpui_kit::{App, Rems, rems};

/// One module mounts per runtime, so the comparison and forge families share
/// this specifier while keeping separate components, contracts, and state.
pub const NATIVE_MODULE: &str = "proofread-native";

pub const PLUGIN_SLOT_HEIGHT: Rems = rems(18.);

pub const PLUGIN_SLOT_MIN_HEIGHT: Rems = rems(2.);

/// Call this once at application startup, before creating an
/// [`ExtensionHost`] or opening a window.
pub fn init(cx: &mut App) {
    gpui_shell::init(cx);
}
