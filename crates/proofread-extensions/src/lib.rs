//! Proofread's extension hosting capability.
//!
//! Extensions are local [GPUI Shell](gpui_shell) scripts loaded at runtime, not
//! compiled Rust modules. This crate owns the narrow lifecycle around them:
//! inert manifest discovery, an explicit approval decision, loading under the
//! manifest's own capability grant, one bounded native slot in which an
//! approved script view is drawn, and the comparison request/result exchange
//! that a loaded plugin's comparison tool answers.
//!
//! # The comparison bridge
//!
//! A plugin declares a comparison contribution from its view's `init` through
//! the host module `proofread`, naming the artifact media type it compares, and
//! supplies its computation as a callback to the native `ComparisonSurface`
//! element. The host supplies the explicitly selected file's original and
//! modified sides — declared media type, schema, and approved bytes — and never
//! interprets the bytes. The plugin parses its own format and returns versioned
//! plain data; the host validates it and draws the result in a host-owned
//! native view. The built-in text comparison remains available with or without
//! a plugin and names an artifact it cannot show rather than presenting it as
//! empty changes.
//!
//! A tool may also declare the additional *source* media types it accepts, so a
//! source that does not know the plugin's format can supply content neutrally:
//! the local Git adapter hands small binary blobs over as
//! `application/octet-stream` with its own schema, the host routes those bytes
//! only to a tool that declared that source media, and the tool validates its
//! own magic and version. The host still never guesses a format, grants raw
//! repository access, or substitutes a file.
//!
//! The host never substitutes one file for another: it carries the file the
//! detail has selected, refuses an artifact whose media type the tool did not
//! declare with both named, and treats a comparison still being prepared as
//! loading rather than unsupported.
//!
//! Requests are stamped with the comparison generation and the plugin load
//! session; a result that does not echo the current generation is refused. On
//! unload, and on a new load, the previous plugin's contributions, selection,
//! request, and result are discarded.
//!
//! # The forge bridge
//!
//! A plugin may also declare a forge provider from the same `init`, through
//! `register_forge_provider`, and answer review requests with the native
//! `ForgeReviews` element. That family is separate: its own contribution
//! contract, load token, generation, result schema, and state. The host
//! validates and translates the supplied reviews into the review model's
//! common identities and comparisons, and the application displays them with
//! the history and detail regions it already owns — there is no
//! forge-specific view hierarchy.
//!
//! A provider declares which operations it supports (`list` a source's reviews,
//! `open` one review from an address, `threads`, `reply`), the web hosts it opens links from, and
//! the API address its requests go to. It never reaches the network and never
//! holds a credential. To get data it answers with a *fetch*: read-only
//! requests by path, which the host resolves against the API address, performs
//! with the connected account's token attached, and answers by calling the
//! provider again with the responses (see `proofread-forge-transport`, the
//! crate that holds the account tokens and makes those requests). File content
//! is referred to by response id and read by the host, so it never crosses the
//! script runtime. A provider's answer is reviews, such a
//! fetch, or a typed failure (account required or rejected, not found,
//! unavailable) that the workspace states to the reviewer in its own words.
//!
//! Two more operations ride on the same contract. `threads` reads an opened
//! review's existing discussion (`proofread.forge-threads/1`: threads at their
//! locations, the conversation, review summaries, and which lists a page bound
//! cut off) with the same read-only fetches; a fetch response also carries the
//! `Link` header so a provider can follow pages. `reply` is the first operation
//! that writes, and a provider can never send by itself: it *prepares* a reply
//! (`proofread.forge-write/1`, one POST by origin-relative path with a JSON body
//! that must carry the reviewer's own text unchanged), the host validates it
//! and the application shows the reviewer where it goes, as which account, and
//! the exact text, and only their confirmation makes the host send it, once, with
//! no redirects and no retry. The answer is handed back to the provider
//! (`written`) so it can describe the created comment
//! (`proofread.forge-comment/1`). The shapes are documented on the `discussion`
//! module of the forge bridge, and on the `proofread-forge-protocol` readers it
//! names; a later write, such as submitting a review, is another prepared
//! operation on this same path.
//!
//! # The grouping bridge
//!
//! Grouping is a third, separate family with its own host function
//! (`register_grouping_provider`) and its own native `GroupingSurface`
//! element. The host describes the open review — whichever source supplied it —
//! as bounded plain data: source identity, then each comparison's identity,
//! snapshot pair, and changed files. The plugin derives ordered groups, and the
//! host validates every group and every destination against that same
//! description before storing it. A group names explicit comparison, snapshot,
//! and file identities; the host never resolves a destination by list position,
//! and an obsolete result or an unknown reference is refused with the offending
//! group named. The application's own review outline presents and navigates the
//! groups, so grouping data stays separate from comparison presentation. A
//! source with no review to describe (the local Git source, while local
//! grouping is suspended) leaves the provider suspended: the outline says it
//! has nothing to organize instead of claiming a computation that is not
//! running.
//!
//! # The handoff bridge
//!
//! A handoff format is a fourth, separate family: its own host function
//! (`register_handoff_format(id, title, mediaType)`), its own native
//! `HandoffFormatter` element, request, answer and state. When the reviewer asks
//! for an agent handoff, the host gives the formatter one JSON request
//! (`proofread.handoff-request/1`) holding only the *selected* findings with
//! their place and surrounding lines, the review's identity, the exact
//! revisions and the reviewer's requested outcome; it never holds unselected
//! findings, the forge selection or summary, coverage, publication history, a
//! token or a local path, and the formatter has no network, forge or account
//! access through this contract. The formatter answers with one document
//! (`proofread.handoff-document/1`: media type, a suggested file name, text).
//! The host refuses a document that breaks the contract (schema or version,
//! more than 512 KiB, unprintable text, an unsafe file name, another media type
//! than the format declared), drops an answer for an older request as stale, and
//! previews, copies and saves exactly the text it accepted. Formats are keyed by
//! id and owned by the plugin load that declared them, so several plugins may
//! each provide formats; unloading one removes its formats without touching the
//! draft or the selection. The request and answer shapes are documented on the
//! `handoff` module and in the bundled Markdown formatter's header.
//!
//! # The analyzer bridge
//!
//! A background analyzer is a fifth, separate family: its own host function
//! (`register_analyzer(id, title)`), its own native `AnalyzerRunner` element,
//! request, result and state. The reviewer starts a run; the host gives the
//! analyzer one JSON request (`proofread.analyzer-request/1`: the review, the
//! revisions and the comparison's files with the content the workspace has
//! loaded) and the analyzer answers, possibly later, with findings and coverage
//! marks (`proofread.analyzer-result/1`). The contract has no operation to
//! select a finding for a destination, choose a verdict, submit, reply or
//! export, or to touch what is not the analyzer's own; the host refuses a result
//! that breaks it as a whole or item by item, and the application writes an
//! accepted one only while the review is still at the comparison the run was
//! started on. The shapes and bounds are documented on the `analyzer` module and
//! in the example package `fixtures/analyzer-plugin`.
//!
//! # The file-filter bridge
//!
//! A file filter is a sixth, separate family: its own host function
//! (`register_file_filter(id, title)`), its own native `FileFilter` element,
//! request, answer and state. It narrows the changed-file list of a branch review
//! (a local branch comparison or a pull request), which the grouping family does
//! not reach: grouping organizes the outline of a sample or a forge's several
//! reviews and allows one owning plugin, while filters are keyed by plugin and id
//! so several plugins may each provide some. The host gives the filter the one
//! comparison's files (id, path, old path and status, at most 1000) and nothing
//! else (`proofread.file-filter-request/1`), validates which files it keeps
//! against that same request (`proofread.file-filter-result/1`: unknown files,
//! duplicates and a stale generation are refused), and the application draws the
//! list, the chooser (naming each filter's provider, "All files" always first) and
//! what a filter hides. The shapes and bounds are documented on the `filter`
//! module and in the example package `fixtures/review-tools-plugin`.
//!
//! # The finding-action bridge
//!
//! A finding action is a seventh, separate family: its own host function
//! (`register_finding_action(id, title)`), native `FindingActionHandler` element,
//! request, answer and state. The reviewer invokes an action on one finding; the
//! host gives it that finding (text, place, snippet, attribution) and the review's
//! identity and revisions, and nothing else of the draft
//! (`proofread.finding-action-request/1`). The answer
//! (`proofread.finding-action-result/1`) carries one effect from a closed set the
//! host applies itself: `suggest-text` (the finding's own editor opens; nothing
//! changes until the reviewer saves) or `copy-text` (the clipboard). The contract
//! has no effect that selects, submits, replies, exports, saves a file, marks
//! coverage, updates the review, or creates or removes a finding; any other effect
//! is refused naming the closed set. The shapes and bounds are documented on the
//! `action` module and in the example package `fixtures/review-tools-plugin`.
//!
//! # Several plugins at once
//!
//! Any number of plugins may be loaded together. Each load gets its own session
//! token. Comparison tools and review groups each have at most one owning
//! plugin: a second plugin that declares a family another already provides
//! fails its own load with a message naming both, and the first keeps working.
//! Handoff formats, file filters and finding actions are keyed (by format id, or
//! by plugin and id) and owned by the plugin load that declared them, so any
//! number of plugins may each provide some.
//! Forge providers are different: each is keyed by its provider id and owned by
//! the plugin that declared it, so the bundled GitHub provider and any other
//! forge plugin work side by side, and only a duplicate provider id is refused.
//! Unloading a plugin releases only what it owns, and a result computed by an
//! unloaded or replaced load is dropped because it does not carry the owning
//! load's token. The runtime offers no public way to identify the calling script
//! view, so the token a plugin received from its own registration call is what
//! binds its surface to its load. This is how trusted plugins compose; it is not
//! an isolation boundary between hostile plugins.
//!
//! # Bundled and manually installed plugins
//!
//! A plugin discovered under [`ExtensionSources::bundled_dir`] is bundled:
//! first-party code shipped with the application, loaded at startup without an
//! approval prompt. Everything else is manually installed: nothing of it runs
//! until the user approves it, and the plugin sheet says plainly that approving
//! it trusts its code with broad access to review data. The bundled directory
//! is searched first, so an installed copy can neither replace a bundled plugin
//! nor borrow its trust.
//!
//! # Threading and cost
//!
//! QuickJS is main-thread only: a plugin's computation runs inside the frame
//! that materializes its surface, under the runtime's layout budget (2 s, with
//! a warning past 100 ms). The host does no comparison work; it prepares the
//! bounded request on GPUI's background executor and lets the plugin compute on
//! at most 64 KiB per artifact side. Truly large or native comparison engines
//! need a separately designed helper boundary.
//!
//! # Authority
//!
//! The runtime grants a plugin exactly the system access its own
//! `gpui-shell.json` requests, starting from the empty set; that is a runtime
//! policy, not a promise about what the plugin's code does with the review data
//! it is given. The fixture plugin requests storage in its own
//! data directory and nothing else: there is no network, subprocess, raw
//! repository filesystem, or checkout capability in its grant.
//!
//! These are in-process capability restrictions, not operating-system
//! isolation. A plugin's script runs inside the Proofread process, and a
//! hostile script is not sandboxed from the host the way a separate process
//! would be.

mod action;
mod action_surface;
mod analyzer;
mod analyzer_surface;
mod authority;
mod blocking;
mod bridge;
mod catalog;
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
mod request;
mod slot;
mod sources;
mod surface;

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
    BranchPull, BranchPullRead, CommitList, ForgeBranchPull, ForgeCapability, ForgeCommit,
    ForgeCommits, ForgeFailure, ForgeFailureKind, ForgeProviderContribution, ForgeRevisions,
    ForgeSubmission, ForgeThreads, ForgeUpdate, ForgeWaiting, ForgeWrite, MAX_COMMITS, MAX_WAITING,
    PreparedReply, PreparedSubmission, ReplyRefusal, ReviewMoved, RevisionCheck, SentFinding,
    SentReview, SubmissionAttempt, SubmitRefusal, WaitingList, WaitingRead, WaitingReview,
    WrittenComment,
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
    ANALYSIS_TIMEOUT, DiscoveryProblem, ExtensionHost, HOST_MODULE_DECLARATIONS, LoadFailure,
    PluginEntry, PluginOrigin, PluginStatus, SubmissionJournal,
};
pub use slot::PluginSlot;
pub use sources::ExtensionSources;

use gpui_kit::{App, Rems, rems};

/// The component module a plugin imports host-provided native elements from.
///
/// One module mounts per runtime, so the comparison and forge families share
/// this specifier while keeping separate components, contracts, and state.
pub const NATIVE_MODULE: &str = "proofread-native";

/// The bounded height of the plugin slot, in rems.
///
/// The slot is a band, not a dock: an approved plugin view draws inside a
/// defined region below the review content and cannot take over the workspace.
pub const PLUGIN_SLOT_HEIGHT: Rems = rems(18.);

/// The least height the plugin slot keeps, however short the window: its
/// heading, with **Unload**.
///
/// The slot is subordinate. It takes at most [`PLUGIN_SLOT_HEIGHT`] for all the
/// plugin views together, and when the detail pane is too short for that and
/// the comparison's share of it, it shrinks, down to this, before the
/// comparison loses its share.
pub const PLUGIN_SLOT_MIN_HEIGHT: Rems = rems(2.);

/// Initialize the script runtime's base layer and style surface.
///
/// Call this once at application startup, before creating an
/// [`ExtensionHost`] or opening a window.
pub fn init(cx: &mut App) {
    gpui_shell::init(cx);
}
