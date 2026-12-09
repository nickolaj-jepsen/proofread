//! The host's edge for every forge answer: the script runtime's value, copied
//! to `proofread-forge-protocol`'s plain data, which is all any answer family
//! reads, whether in the protocol crate or still in the host.

use gpui_shell::ComponentDataValue;
use proofread_forge_protocol::{MAX_TEXT_BYTES, MAX_VALUES, Value};

/// `value` as plain data.
///
/// Every value and every byte of text, field names included, counts against
/// the protocol's bounds as it is copied, and nothing is allocated ahead of
/// what was counted. An answer past them is refused before more of it is
/// copied, however long its lists; the runtime never hands over one that is.
pub(crate) fn plain(value: &ComponentDataValue) -> Result<Value, String> {
    copy(
        value,
        &mut Left {
            values: MAX_VALUES,
            text: MAX_TEXT_BYTES,
        },
    )
}

struct Left {
    values: usize,
    text: usize,
}

impl Left {
    fn text(&mut self, text: &str) -> Result<String, String> {
        self.text = self.text.checked_sub(text.len()).ok_or_else(|| {
            format!("the answer carries more than {MAX_TEXT_BYTES} bytes of text")
        })?;
        Ok(text.to_owned())
    }
}

fn copy(value: &ComponentDataValue, left: &mut Left) -> Result<Value, String> {
    left.values = left
        .values
        .checked_sub(1)
        .ok_or_else(|| format!("the answer carries more than {MAX_VALUES} values"))?;
    Ok(match value {
        ComponentDataValue::Null => Value::Null,
        ComponentDataValue::Boolean(value) => Value::Boolean(*value),
        ComponentDataValue::Number(value) => Value::Number(*value),
        ComponentDataValue::String(text) => Value::String(left.text(text)?),
        ComponentDataValue::Array(items) => {
            let mut copied = Vec::new();
            for item in items {
                copied.push(copy(item, left)?);
            }
            Value::Array(copied)
        }
        ComponentDataValue::Object(fields) => {
            let mut copied = Vec::new();
            for (name, value) in fields {
                copied.push((left.text(name)?, copy(value, left)?));
            }
            Value::Object(copied)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_is_copied_as_it_was_given() {
        let given = ComponentDataValue::Object(vec![
            ("none".to_owned(), ComponentDataValue::Null),
            ("yes".to_owned(), ComponentDataValue::Boolean(true)),
            (
                "row".to_owned(),
                ComponentDataValue::Array(vec![
                    ComponentDataValue::Number(1.5),
                    ComponentDataValue::String("ada".to_owned()),
                ]),
            ),
        ]);
        assert_eq!(
            plain(&given),
            Ok(Value::Object(vec![
                ("none".to_owned(), Value::Null),
                ("yes".to_owned(), Value::Boolean(true)),
                (
                    "row".to_owned(),
                    Value::Array(vec![Value::Number(1.5), Value::String("ada".to_owned())]),
                ),
            ]))
        );
    }

    #[test]
    fn an_answer_past_the_protocols_bounds_is_refused_while_it_is_copied() {
        let nulls = |count| ComponentDataValue::Array(vec![ComponentDataValue::Null; count]);
        assert!(
            plain(&nulls(MAX_VALUES - 1)).is_ok(),
            "the list and its values"
        );
        let error = plain(&nulls(MAX_VALUES)).expect_err("one value too many");
        assert!(error.contains("4096 values"), "{error}");

        let text = |name: &str, bytes| {
            ComponentDataValue::Object(vec![(
                name.to_owned(),
                ComponentDataValue::String("a".repeat(bytes)),
            )])
        };
        assert!(plain(&text("", MAX_TEXT_BYTES)).is_ok());
        let error = plain(&text("k", MAX_TEXT_BYTES)).expect_err("a field name counts too");
        assert!(error.contains("bytes of text"), "{error}");
    }
}
