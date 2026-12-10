//! The bound on one artifact side.

/// The most bytes one artifact side may carry.
///
/// The bound keeps a request a known, small cost: the proof is for a synthetic
/// artifact, not for whole binaries or media. A side over the bound is refused
/// rather than silently truncated.
///
/// This is the bound the boundary enforces on decoded content, in both
/// directions. Content crosses the script runtime as a canonical base64 string
/// (`proofread-extensions`'s `wire` module), so the encoded form is checked
/// against this bound before anything is allocated or decoded; the runtime's own
/// per-value limits then apply to the encoded text, which spends them on one
/// string rather than one node per byte.
pub const MAX_ARTIFACT_SIDE_BYTES: usize = 64 * 1024;

/// The most bytes one text side may carry.
///
/// A Git source describes a larger side instead of loading it, so a commit with
/// a large file never stalls on its content, and a serialized text side over
/// the bound is refused when it is read.
pub const MAX_TEXT_SIDE_BYTES: usize = 512 * 1024;
