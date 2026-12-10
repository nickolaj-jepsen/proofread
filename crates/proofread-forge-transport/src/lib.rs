//! The authenticated forge transport: the accounts the reviewer connected and
//! the requests the host makes with them on a forge provider's behalf.
//!
//! This crate holds the account tokens and links the HTTP client, and the
//! boundary guard (`scripts/check-crate-boundaries.py`, `TRANSPORT_RULE`) keeps
//! it from linking GPUI, the script runtime, the extension host or the window.
//! A token never leaves it: [`accounts::AccountStore`] keeps, checks and
//! forgets one but hands none out, and [`exchange::perform`] and
//! [`exchange::perform_write`] read it from the store and attach it
//! themselves, only to the origin it was connected for. Requests and responses
//! are `proofread-forge-protocol`'s.

pub mod accounts;
pub mod exchange;
