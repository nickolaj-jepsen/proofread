//! A forge provider's answers, read without the script runtime.
//!
//! The host receives a provider's answer from the script runtime, converts it
//! at its own edge to plain data ([`Value`]) and hands it here with the
//! identity of the request it must answer ([`Request`]). What is read here is
//! only that data: no account, credential, network or window is reachable, so
//! an answer cannot gain any of them by being read. A discussion answer is
//! read into the review's own headless records (`proofread-review`), so a
//! comment or thread has one owner and is not copied across this edge.
//!
//! Every answer family is read here: [`translate_answer`] reads an answer by
//! its schema, so the host converts each answer once, at its edge, and makes
//! one call. The host keeps what acts on an answer: the fetch transport with
//! the reviewer's account, approval, a plugin's lifecycle and the window.

mod answer;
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
pub use comment::{COMMENT_SCHEMA, translate_comment};
pub use commits::{COMMITS_SCHEMA, CommitList, ForgeCommit, MAX_COMMITS, translate_commits};
pub use failure::{FAILURE_SCHEMA, ForgeFailure, ForgeFailureKind, translate_failure};
pub use fetch::{
    BodyUse, FETCH_SCHEMA, MAX_REQUESTS_PER_ROUND, ProviderRequest, ProviderResponse,
    translate_fetch,
};
pub use fields::{
    MAX_PATH, MAX_REVISION_ID, MAX_REVISION_NAME, body_text, flag, identity, is_identity,
    is_media_type, one_line, optional, short_text, text, validate_path,
};
pub use review::{ReviewWrite, WrittenComment, event_of};
pub use reviews::{MAX_FILES, REVIEWS_SCHEMA, fetched_content, translate_reviews};
pub use revisions::{ForgeRevisions, REVISIONS_SCHEMA, translate_revisions};
pub use submitted::{CreatedReview, SUBMITTED_SCHEMA, translate_submitted};
pub use threads::{THREADS_SCHEMA, translate_threads};
pub use value::{
    MAX_TEXT_BYTES, MAX_VALUES, Operation, Request, Value, as_array, as_object, as_string,
    describe, echo, field, only,
};
pub use waiting::{MAX_WAITING, WAITING_SCHEMA, WaitingList, WaitingReview, translate_waiting};
pub use write::{MAX_SUBMISSION_WRITE_BYTES, PreparedWrite, WRITE_SCHEMA, translate_write};
