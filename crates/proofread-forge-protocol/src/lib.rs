//! A forge provider's answers, read without the script runtime.
//!
//! The host receives a provider's answer from the script runtime, converts it
//! at its own edge to plain data ([`Value`]) and hands it here with the
//! identity of the request it must answer ([`Request`]). What is read here is
//! only that data: no account, credential, network or window is reachable, so
//! an answer cannot gain any of them by being read.
//!
//! The answer families move here one at a time; the rest are still read by
//! the host in `proofread-extensions`.

mod value;
mod waiting;

pub use value::{MAX_TEXT_BYTES, MAX_VALUES, Operation, Request, Value};
pub use waiting::{MAX_WAITING, WAITING_SCHEMA, WaitingList, WaitingReview, translate_waiting};
