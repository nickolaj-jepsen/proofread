//! How approved content crosses the script runtime's plain-data boundary.
//!
//! The runtime marshals a returned value node by node and counts every array
//! element, so carrying bytes as a number array spends the whole envelope on
//! the first few kilobytes. Approved content therefore crosses as a **string**
//! in one strict, canonical base64 form, declared by the `encoding` field
//! beside it. The core review model still carries opaque bytes with their media
//! type and schema; only this boundary knows how those bytes are spelled.
//!
//! The form itself, and its strict, bounded decoding, are
//! [`proofread_comparison::base64`]'s: the remote helper's messages carry bytes
//! the same way.
//!
//! This is an experimental wire contract for the feasibility proof, not a
//! production-stable SDK. Its version belongs to the contract that carries it.

pub(crate) use proofread_comparison::base64::decode;
pub use proofread_comparison::base64::encode;

/// The one content encoding this boundary carries.
pub const CONTENT_ENCODING_BASE64: &str = "base64";
