//! The history pane: what a reviewer chooses the next thing to read from.
//!
//! [`graph`] is the pure lane model that turns a repository's commits into
//! drawable rows; [`history`] draws an opened repository's commit rows and a
//! review source's comparison list; [`identity`] names their elements. The
//! pane takes narrow inputs — the adapter's history records, their graph rows,
//! the checked-out ref, the selection and the moment ages are read against —
//! and its one intent is a request to select a comparison
//! ([`history::SelectHandler`]). The window decides what those are and what a
//! selection does.

pub mod graph;
pub mod history;
pub mod identity;
