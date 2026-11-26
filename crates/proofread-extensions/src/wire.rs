//! How approved content crosses the script runtime's plain-data boundary.
//!
//! The runtime marshals a returned value node by node and counts every array
//! element, so carrying bytes as a number array spends the whole envelope on
//! the first few kilobytes. Approved content therefore crosses as a **string**
//! in one strict, canonical base64 form, declared by the `encoding` field
//! beside it. The core review model still carries opaque bytes with their media
//! type and schema; only this boundary knows how those bytes are spelled.
//!
//! The decoding is strict on purpose. A value that is not canonical base64 is
//! refused with the reason, never repaired, and the decoded size is checked
//! against the contract's bounds *before* the bytes are allocated, so an
//! oversized or malformed answer costs a string read rather than a large
//! allocation.
//!
//! This is an experimental wire contract for the feasibility proof, not a
//! production-stable SDK. Its version belongs to the contract that carries it.

use proofread_review::MAX_ARTIFACT_SIDE_BYTES;

/// The one content encoding this boundary carries.
pub(crate) const CONTENT_ENCODING_BASE64: &str = "base64";

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The longest encoded string a side within `bytes` may occupy.
///
/// Used as a cheap upper bound before any decoding work: canonical base64 is
/// four characters per three bytes, rounded up to a whole quantum.
pub(crate) fn max_encoded_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// Encodes bytes as canonical, padded base64.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(max_encoded_len(bytes.len()));
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |byte| u32::from(*byte));
        let b2 = chunk.get(2).map_or(0, |byte| u32::from(*byte));
        let quantum = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(quantum >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(quantum >> 12) as usize & 0x3f] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(quantum >> 6) as usize & 0x3f] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[quantum as usize & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodes canonical base64 into `budget` bytes of remaining content.
///
/// `budget` is the aggregate bound shared by every side of one answer; it is
/// reduced by the decoded length only once the value has passed every check.
pub(crate) fn decode(value: &str, at: &str, budget: &mut usize) -> Result<Vec<u8>, String> {
    if !value.len().is_multiple_of(4) {
        return Err(format!(
            "{at} is not canonical base64: {} characters is not a whole four-character \
             quantum (the content encoding is `{CONTENT_ENCODING_BASE64}`)",
            value.len()
        ));
    }
    if value.len() > max_encoded_len(MAX_ARTIFACT_SIDE_BYTES) {
        return Err(format!(
            "{at} is {} encoded characters; at most {MAX_ARTIFACT_SIDE_BYTES} bytes per side \
             are carried",
            value.len()
        ));
    }
    let padding = if value.ends_with("==") {
        2
    } else if value.ends_with('=') {
        1
    } else {
        0
    };
    let bytes_len = value.len() / 4 * 3 - padding;
    if bytes_len > MAX_ARTIFACT_SIDE_BYTES {
        return Err(format!(
            "{at} carries {bytes_len} bytes; at most {MAX_ARTIFACT_SIDE_BYTES} bytes per side \
             are carried"
        ));
    }
    if bytes_len > *budget {
        return Err(format!(
            "{at} carries {bytes_len} bytes; the remaining approved content budget is {budget} \
             bytes"
        ));
    }
    let mut out = Vec::with_capacity(bytes_len);
    let text = value.as_bytes();
    let mut index = 0;
    while index + 4 <= text.len() {
        let quantum = &text[index..index + 4];
        let last = index + 4 == text.len();
        // Padding belongs to the final quantum only; every earlier quantum
        // carries three whole bytes.
        let pad = if last { padding } else { 0 };
        let mut sextets = [0u8; 4];
        for (slot, ch) in quantum.iter().enumerate() {
            let padded = *ch == b'=' && last && slot >= 2;
            if padded {
                // Padding is only valid at the end and only in the last two
                // positions of the final quantum.
                if !quantum[slot..].iter().all(|ch| *ch == b'=') {
                    return Err(format!(
                        "{at} is not canonical base64: padding inside the value"
                    ));
                }
                sextets[slot] = 0;
            } else {
                sextets[slot] = sextet(*ch).ok_or_else(|| {
                    format!(
                        "{at} is not canonical base64: character `{}` is outside the alphabet",
                        char::from(*ch)
                    )
                })?;
            }
        }
        if pad > 0 {
            // A canonical encoding leaves the unused trailing bits of the final
            // quantum zero; a value that does not is a second spelling of the
            // same bytes and is refused rather than accepted in two forms. One
            // padding character carries three used sextets (two whole bytes), two
            // padding characters carry two (one whole byte).
            let spare = match pad {
                2 => sextets[1] & 0b1111,
                _ => sextets[2] & 0b11,
            };
            if spare != 0 {
                return Err(format!(
                    "{at} is not canonical base64: the trailing bits of the final quantum are \
                     not zero"
                ));
            }
        }
        let bits = (u32::from(sextets[0]) << 18)
            | (u32::from(sextets[1]) << 12)
            | (u32::from(sextets[2]) << 6)
            | u32::from(sextets[3]);
        out.push((bits >> 16) as u8);
        if pad < 2 {
            out.push((bits >> 8) as u8);
        }
        if pad < 1 {
            out.push(bits as u8);
        }
        index += 4;
    }
    if out.len() != bytes_len {
        return Err(format!(
            "{at} decoded to {} bytes, but its length said {bytes_len}",
            out.len()
        ));
    }
    *budget -= bytes_len;
    Ok(out)
}

fn sextet(ch: u8) -> Option<u8> {
    ALPHABET
        .iter()
        .position(|candidate| *candidate == ch)
        .map(|index| index as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget() -> usize {
        crate::forge::MAX_RESULT_BYTES
    }

    #[test]
    fn a_round_trip_preserves_every_byte() {
        for length in 0..=64usize {
            let bytes: Vec<u8> = (0..length).map(|index| (index * 7 % 251) as u8).collect();
            let encoded = encode(&bytes);
            assert!(encoded.len().is_multiple_of(4));
            assert_eq!(
                decode(&encoded, "side", &mut budget()),
                Ok(bytes),
                "{encoded}"
            );
        }
    }

    #[test]
    fn decoding_refuses_anything_that_is_not_canonical_base64() {
        assert!(decode("QQ==", "side", &mut budget()).is_ok());
        assert!(decode("QQ", "side", &mut budget()).is_err(), "unpadded");
        assert!(
            decode("Q===", "side", &mut budget()).is_err(),
            "over-padded"
        );
        assert!(decode("Q===", "side", &mut budget()).is_err());
        assert!(
            decode("QR==", "side", &mut budget()).is_err(),
            "non-zero spare bits"
        );
        assert!(
            decode("QQ==QQ==", "side", &mut budget()).is_err(),
            "padding inside"
        );
        assert!(
            decode("Q$==", "side", &mut budget()).is_err(),
            "outside the alphabet"
        );
        assert!(decode("QQ=QQQ", "side", &mut budget()).is_err());
    }

    #[test]
    fn a_side_and_the_aggregate_are_bounded_before_decoding() {
        let side = encode(&vec![0u8; MAX_ARTIFACT_SIDE_BYTES]);
        assert!(decode(&side, "side", &mut budget()).is_ok());

        let over = encode(&vec![0u8; MAX_ARTIFACT_SIDE_BYTES + 1]);
        let refused = decode(&over, "side", &mut budget()).unwrap_err();
        assert!(refused.contains("at most"), "{refused}");

        let mut small = 16;
        let refused = decode(&side, "side", &mut small).unwrap_err();
        assert!(
            refused.contains("remaining approved content budget"),
            "{refused}"
        );
    }
}
