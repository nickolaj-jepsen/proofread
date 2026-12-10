//! A forge provider's answers, read without the script runtime.
//!
//! The host receives a provider's answer from the script runtime, converts it
//! at its own edge to plain data ([`Value`]) and hands it here with the
//! identity of the request it must answer ([`Request`]). What is read here is
//! only that data: no account, credential, network or window is reachable, so
//! an answer cannot gain any of them by being read. A discussion answer is
//! read into the shared discussion's own headless records
//! (`proofread-review-discussion`), so a comment or thread has one owner and is
//! not copied across this edge.
//!
//! Every answer family is read here: [`translate_answer`] reads an answer by
//! its schema, so the host converts each answer once, at its edge, and makes
//! one call. The host keeps what acts on an answer: approval, a plugin's
//! lifecycle and the window; the fetch transport with the reviewer's account
//! belongs to `proofread-forge-transport`.

mod answer;
mod branch_pull;
mod comment;
mod commits;
mod failure;
mod fetch;
mod fields;
mod review;
mod reviews;
mod revisions;
mod submitted;
mod threads;
mod value;
mod waiting;
pub mod wire;
mod write;

pub use answer::{Answer, translate_answer};
pub use branch_pull::{BRANCH_PULL_SCHEMA, BranchPull, translate_branch_pull};
pub use commits::{CommitList, ForgeCommit, MAX_COMMITS, translate_commits};
pub use failure::{ForgeFailure, ForgeFailureKind};
pub use fetch::{BodyUse, ProviderRequest, ProviderResponse, translate_fetch};
pub use fields::{MAX_REVISION_ID, is_identity};
pub use review::{ReviewWrite, WrittenComment};
pub use reviews::{MAX_FILES, REVIEWS_SCHEMA, fetched_content};
pub use revisions::{ForgeRevisions, REVISIONS_SCHEMA, translate_revisions};
pub use submitted::{CreatedReview, SUBMITTED_SCHEMA};
pub use value::{MAX_TEXT_BYTES, MAX_VALUES, Operation, Request, Value};
pub use waiting::{MAX_WAITING, WAITING_SCHEMA, WaitingList, WaitingReview, translate_waiting};
pub use write::{MAX_SUBMISSION_WRITE_BYTES, PreparedWrite, WRITE_SCHEMA};
