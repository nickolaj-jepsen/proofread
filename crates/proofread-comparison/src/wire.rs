//! The checked serialized forms of content: bounded text and canonical base64
//! artifact bytes. Both refuse an oversized value before allocating it.

use std::fmt;
use std::sync::Arc;

use serde::de::{self, Deserializer, Visitor};

use crate::MAX_TEXT_SIDE_BYTES;

/// Reads one string through `check`, borrowed where the format allows, so a
/// value is refused before it is copied.
fn read_str<'de, D, T>(
    deserializer: D,
    expecting: &'static str,
    check: impl FnOnce(&str) -> Result<T, String>,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
{
    struct Checked<F>(&'static str, F);

    impl<T, F: FnOnce(&str) -> Result<T, String>> Visitor<'_> for Checked<F> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.0)
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<T, E> {
            (self.1)(value).map_err(E::custom)
        }
    }

    deserializer.deserialize_str(Checked(expecting, check))
}

/// A text side, at most [`MAX_TEXT_SIDE_BYTES`].
pub(crate) fn bounded_text<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Arc<str>, D::Error> {
    read_str(deserializer, "a text side", |text| {
        if text.len() > MAX_TEXT_SIDE_BYTES {
            return Err(format!(
                "a text side of {} bytes is over the {MAX_TEXT_SIDE_BYTES}-byte bound",
                text.len()
            ));
        }
        Ok(Arc::from(text))
    })
}

/// An artifact side's bytes as canonical base64, at most
/// [`crate::MAX_ARTIFACT_SIDE_BYTES`].
pub(crate) mod artifact_bytes {
    use std::sync::Arc;

    use serde::{Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(
        bytes: &Arc<[u8]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&crate::base64::encode(bytes))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<[u8]>, D::Error> {
        super::read_str(deserializer, "an artifact side as base64", |value| {
            // One side's own bound is the only one: there is no shared budget.
            let mut budget = usize::MAX;
            crate::base64::decode(value, "an artifact side", &mut budget).map(Arc::from)
        })
    }
}
