pub(crate) use proofread_comparison::base64::decode;
pub use proofread_comparison::base64::encode;

// The runtime marshals a returned value node by node and counts every array
// element, so carrying bytes as a number array spends the whole envelope on
// the first few kilobytes.
pub const CONTENT_ENCODING_BASE64: &str = "base64";
