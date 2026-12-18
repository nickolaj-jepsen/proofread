use proofread_coverage::CoverageMode;
use serde_json::Value;

pub struct Key<T: 'static> {
    pub(crate) name: &'static str,
    pub(crate) default: fn() -> T,
    pub(crate) read: fn(&Value) -> Option<T>,
    pub(crate) write: fn(&T) -> Value,
}

pub static COVERAGE: Key<CoverageMode> = Key {
    name: "coverage",
    default: CoverageMode::default,
    read: |value| CoverageMode::from_token(value.as_str()?),
    write: |mode| mode.token().into(),
};

/// A key that is not listed here is never read from a file. `version`,
/// `managed_by` and `plugins` are taken by the documents themselves.
pub(crate) static KEYS: &[&dyn Known] = &[&COVERAGE];

pub(crate) trait Known: Sync {
    fn name(&self) -> &'static str;
    fn accepts(&self, value: &Value) -> bool;
    fn default_value(&self) -> Value;
}

impl<T: 'static> Known for Key<T> {
    fn name(&self) -> &'static str {
        self.name
    }

    fn accepts(&self, value: &Value) -> bool {
        (self.read)(value).is_some()
    }

    fn default_value(&self) -> Value {
        (self.write)(&(self.default)())
    }
}

pub(crate) fn default_value(name: &str) -> Value {
    KEYS.iter()
        .find(|key| key.name() == name)
        .map_or(Value::Null, |key| key.default_value())
}
