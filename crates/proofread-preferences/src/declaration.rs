//! The settings a plugin declares, in `proofread-plugin.json` beside its
//! manifest. Reading it runs none of the plugin's code.
//!
//! ```json
//! {
//!   "version": 1,
//!   "settings": [
//!     { "key": "address", "type": "text", "title": "Service address",
//!       "description": "An https address.", "required": true },
//!     { "key": "wrap", "type": "switch", "title": "Wrap lines", "default": true },
//!     { "key": "rows", "type": "number", "title": "Rows", "min": 1, "max": 9, "step": 1,
//!       "unit": "rows", "default": 3 },
//!     { "key": "order", "type": "choice", "title": "Order", "default": "file",
//!       "options": [{ "value": "file", "title": "File" }, { "value": "age", "title": "Age" }] },
//!     { "key": "notes", "type": "folder", "title": "Notes folder", "default": "~" },
//!     { "key": "api_key", "type": "secret", "title": "API key" }
//!   ]
//! }
//! ```
//!
//! `key`, `type` and `title` are needed, and so is what the example gives a
//! number and a choice, but for `unit`. `description`, `default` and `required`
//! are not. A switch without a default is off, and a secret has none. A number
//! is `min`, a whole count of steps from it, or `max`. A key is a to z, 0 to 9
//! and `_`, and starts with a letter. Fields that are not known are ignored.
//!
//! The plugin reads the values with `claim_settings` and `read_setting`.

use std::path::Path;

use serde_json::{Map, Value};

use crate::keys::{MAX_NUMBER, number_value, text};

pub const PLUGIN_FILE: &str = "proofread-plugin.json";

/// The largest such file that is read, in bytes.
pub const MAX_PLUGIN_FILE: usize = 64 * 1024;

/// How many settings one plugin can have.
const MAX_PLUGIN_SETTINGS: usize = 32;

const VERSION: u64 = 1;

const MAX_KEY: usize = 64;
const MAX_TITLE: usize = 80;
const MAX_DESCRIPTION: usize = 300;
const MAX_UNIT: usize = 16;
const MAX_OPTIONS: usize = 32;

/// The part of a step that a number can be off it by how it was computed.
const STEP_NOISE: f64 = 1e-6;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginSettings {
    settings: Vec<PluginSetting>,
    problems: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PluginSetting {
    key: String,
    title: String,
    description: Option<String>,
    is_required: bool,
    kind: SettingKind,
    default: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingKind {
    Switch,
    Text,
    Number(NumberRange),
    Choice(Vec<SettingOption>),
    /// An absolute path, or one that starts with `~`, the home folder.
    Folder,
    /// Never a preference: it is kept in a file of its own.
    Secret,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumberRange {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingOption {
    pub value: String,
    pub title: String,
}

impl PluginSettings {
    /// Settings that cannot be read are told of in [`problems`](Self::problems)
    /// and hide no other.
    pub fn parse(source: &str) -> Self {
        match settings_in(source) {
            Ok(entries) => Self::of(&entries),
            Err(why) => Self::unreadable(&why),
        }
    }

    /// `why` completes "it …".
    pub fn unreadable(why: &str) -> Self {
        Self {
            settings: Vec::new(),
            problems: vec![format!(
                "{PLUGIN_FILE} says what can be set here, and it {why}."
            )],
        }
    }

    fn of(entries: &[Value]) -> Self {
        let mut read = Self::default();
        for (at, entry) in entries.iter().enumerate().take(MAX_PLUGIN_SETTINGS) {
            let setting = PluginSetting::parse(entry).and_then(|setting| {
                let is_taken = read.setting(&setting.key).is_some();
                if is_taken {
                    Err("another setting has the same key".to_owned())
                } else {
                    Ok(setting)
                }
            });
            match setting {
                Ok(setting) => read.settings.push(setting),
                Err(why) => read
                    .problems
                    .push(format!("{} cannot be shown: {why}.", name_of(entry, at))),
            }
        }
        if entries.len() > MAX_PLUGIN_SETTINGS {
            read.problems.push(format!(
                "It declares {} settings, and only the first {MAX_PLUGIN_SETTINGS} are read.",
                entries.len()
            ));
        }
        read
    }

    /// In the order they were declared.
    pub fn settings(&self) -> &[PluginSetting] {
        &self.settings
    }

    /// What could not be read and why, in sentences.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub fn setting(&self, key: &str) -> Option<&PluginSetting> {
        self.settings.iter().find(|setting| setting.key == key)
    }
}

impl PluginSetting {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// Whether the plugin says it does not work without a value.
    pub fn is_required(&self) -> bool {
        self.is_required
    }

    pub fn kind(&self) -> &SettingKind {
        &self.kind
    }

    /// A secret accepts none: a value for it is never read from a preference.
    pub fn accepts(&self, value: &Value) -> bool {
        self.kind.accepts(value)
    }

    /// The value it has when none is chosen.
    pub fn default_value(&self) -> Option<&Value> {
        self.default.as_ref()
    }

    fn parse(entry: &Value) -> Result<Self, String> {
        let fields = entry.as_object().ok_or("it is not a JSON object")?;
        let key = fields
            .get("key")
            .and_then(Value::as_str)
            .ok_or("it has no key")?;
        if !is_key(key) {
            return Err(format!(
                "its key can hold only a to z, 0 to 9 and _, starting with a letter, at most \
                 {MAX_KEY} of them"
            ));
        }
        let title = words(fields, "title", MAX_TITLE)?.ok_or("it has no title")?;
        let kind = SettingKind::parse(fields)?;
        let default = match (&kind, fields.get("default")) {
            (SettingKind::Switch, None | Some(Value::Null)) => Some(false.into()),
            (_, None | Some(Value::Null)) => None,
            (SettingKind::Secret, Some(_)) => return Err("a secret has no default".to_owned()),
            (kind, Some(default)) if kind.accepts(default) => Some(match default.as_f64() {
                Some(number) => number_value(number),
                None => default.clone(),
            }),
            _ => return Err("its default is not a value it accepts".to_owned()),
        };
        Ok(Self {
            key: key.to_owned(),
            title,
            description: words(fields, "description", MAX_DESCRIPTION)?,
            is_required: match fields.get("required") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(is_required)) => *is_required && kind != SettingKind::Switch,
                Some(_) => return Err("its \"required\" is not true or false".to_owned()),
            },
            kind,
            default,
        })
    }
}

impl SettingKind {
    fn parse(fields: &Map<String, Value>) -> Result<Self, String> {
        let name = fields
            .get("type")
            .and_then(Value::as_str)
            .ok_or("it has no type")?;
        Ok(match name {
            "switch" => Self::Switch,
            "text" => Self::Text,
            "number" => Self::Number(NumberRange::parse(fields)?),
            "choice" => Self::Choice(options(fields)?),
            "folder" => Self::Folder,
            "secret" => Self::Secret,
            _ => return Err("this Proofread does not know its type".to_owned()),
        })
    }

    pub fn accepts(&self, value: &Value) -> bool {
        let is_text = || text(value).is_some_and(|usable| Some(usable.as_str()) == value.as_str());
        match self {
            Self::Switch => value.is_boolean(),
            Self::Text => is_text(),
            Self::Number(range) => value.as_f64().is_some_and(|number| range.holds(number)),
            Self::Choice(options) => value
                .as_str()
                .is_some_and(|value| options.iter().any(|option| option.value == value)),
            Self::Folder => is_text() && value.as_str().is_some_and(is_folder),
            Self::Secret => false,
        }
    }
}

/// Whether a text names a folder in full.
fn is_folder(text: &str) -> bool {
    text == "~" || text.starts_with("~/") || Path::new(text).is_absolute()
}

impl NumberRange {
    fn parse(fields: &Map<String, Value>) -> Result<Self, String> {
        let number = |name: &str| {
            fields
                .get(name)
                .and_then(Value::as_f64)
                .filter(|number| number.abs() <= MAX_NUMBER)
                .ok_or_else(|| format!("a number needs a \"{name}\""))
        };
        let range = Self {
            min: number("min")?,
            max: number("max")?,
            step: number("step")?,
            unit: words(fields, "unit", MAX_UNIT)?,
        };
        if range.min >= range.max {
            return Err("its \"max\" is not more than its \"min\"".to_owned());
        }
        if range.step <= 0.0 || range.step > range.max - range.min {
            return Err("its \"step\" does not fit between its \"min\" and \"max\"".to_owned());
        }
        Ok(range)
    }

    fn holds(&self, number: f64) -> bool {
        (self.min..=self.max).contains(&number)
            && (self.nearest(number) - number).abs() <= self.step * STEP_NOISE
    }

    /// The nearest number it accepts.
    pub fn nearest(&self, number: f64) -> f64 {
        let number = number.clamp(self.min, self.max);
        let on_a_step = self.after(((number - self.min) / self.step).round());
        if self.max - number < (on_a_step - number).abs() {
            self.max
        } else {
            on_a_step
        }
    }

    fn after(&self, steps: f64) -> f64 {
        let number = self.min + steps * self.step;
        // What adding tenths leaves behind.
        ((number * 1e9).round() / 1e9).clamp(self.min, self.max)
    }

    /// The next number a step away from `from`, `None` at the end. Without a
    /// number either way leads to the least.
    pub fn step(&self, from: Option<f64>, up: bool) -> Option<f64> {
        let Some(from) = from else {
            return Some(self.min);
        };
        // The most need not be on a step: the way down from it leads to the
        // last one before it.
        let steps = (from - self.min) / self.step;
        let next = self.after(if up {
            (steps + STEP_NOISE).floor() + 1.
        } else {
            (steps - STEP_NOISE).ceil() - 1.
        });
        (next != from).then_some(next)
    }

    /// The number as it is shown, with its unit.
    pub fn words(&self, number: f64) -> String {
        match &self.unit {
            Some(unit) => format!("{number} {unit}"),
            None => number.to_string(),
        }
    }
}

fn options(fields: &Map<String, Value>) -> Result<Vec<SettingOption>, String> {
    let entries = fields
        .get("options")
        .and_then(Value::as_array)
        .filter(|options| !options.is_empty())
        .ok_or("it has no options to choose from")?;
    if entries.len() > MAX_OPTIONS {
        return Err(format!("it has more than {MAX_OPTIONS} options"));
    }
    let mut options: Vec<SettingOption> = Vec::new();
    for entry in entries {
        let value = entry
            .get("value")
            .filter(|value| {
                text(value).is_some_and(|usable| Some(usable.as_str()) == value.as_str())
            })
            .and_then(Value::as_str)
            .ok_or("one of its options has no value")?;
        let title = entry
            .as_object()
            .and_then(|entry| words(entry, "title", MAX_TITLE).transpose())
            .ok_or("one of its options has no title")??;
        if options.iter().any(|option| option.value == value) {
            return Err("two of its options have the same value".to_owned());
        }
        options.push(SettingOption {
            value: value.to_owned(),
            title,
        });
    }
    Ok(options)
}

fn settings_in(source: &str) -> Result<Vec<Value>, String> {
    let Ok(Value::Object(mut file)) = serde_json::from_str(source) else {
        return Err("is not a JSON object".to_owned());
    };
    match file.get("version") {
        Some(version) if version.as_u64() == Some(VERSION) => {}
        Some(_) => return Err("needs a newer Proofread".to_owned()),
        None => {
            return Err(format!(
                "has no version; it should say \"version\": {VERSION}"
            ));
        }
    }
    match file.remove("settings") {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => Ok(entries),
        Some(_) => Err("has something else in place of its list of settings".to_owned()),
    }
}

fn is_key(key: &str) -> bool {
    key.len() <= MAX_KEY
        && key.starts_with(|first: char| first.is_ascii_lowercase())
        && key
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

/// What a person is called to read, on one line.
fn words(fields: &Map<String, Value>, name: &str, most: usize) -> Result<Option<String>, String> {
    let Some(value) = fields.get(name).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let text = value
        .as_str()
        .ok_or_else(|| format!("its {name} is not text"))?
        .trim();
    if text.chars().count() > most {
        return Err(format!("its {name} is longer than {most} characters"));
    }
    if text.chars().any(is_unseen) {
        return Err(format!(
            "its {name} holds characters that cannot be seen or a line break"
        ));
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// What moves or hides the text around it.
fn is_unseen(ch: char) -> bool {
    ch.is_control()
        || matches!(ch,
            '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// The name of an entry that could not be read.
fn name_of(entry: &Value, at: usize) -> String {
    let said = entry.as_object().and_then(|fields| {
        let title = words(fields, "title", MAX_TITLE).ok().flatten();
        title.or_else(|| words(fields, "key", MAX_KEY).ok().flatten())
    });
    match said {
        Some(name) => format!("“{name}”"),
        None => format!("Setting {}", at + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(settings: Value) -> PluginSettings {
        PluginSettings::parse(&json!({"version": 1, "settings": settings}).to_string())
    }

    fn one(setting: Value) -> PluginSetting {
        let read = parse(json!([setting]));
        assert!(read.problems().is_empty(), "{:?}", read.problems());
        read.settings()[0].clone()
    }

    fn refused(setting: Value) -> String {
        let read = parse(json!([setting]));
        assert!(read.settings().is_empty(), "{read:?}");
        let [why] = read.problems() else {
            panic!("{read:?}");
        };
        why.clone()
    }

    #[test]
    fn every_type_is_read_in_the_order_it_stands_in() {
        let read = parse(json!([
            {"key": "a", "type": "switch", "title": "A", "default": true, "later": 1},
            {"key": "b", "type": "text", "title": "B", "description": "Words.", "required": true},
            {"key": "c", "type": "number", "title": "C", "min": 0, "max": 9, "step": 1,
             "unit": "lines", "default": 3.0},
            {"key": "d", "type": "choice", "title": "D", "default": "y",
             "options": [{"value": "x", "title": "X"}, {"value": "y", "title": "Y"}]},
            {"key": "e", "type": "folder", "title": "E", "default": "~/notes"},
            {"key": "f", "type": "secret", "title": "F"},
        ]));
        assert!(read.problems().is_empty(), "{:?}", read.problems());
        let keys: Vec<&str> = read.settings().iter().map(PluginSetting::key).collect();
        assert_eq!(keys, ["a", "b", "c", "d", "e", "f"]);
        let default = |key: &str| read.setting(key).unwrap().default_value().cloned();
        assert_eq!(default("a"), Some(json!(true)));
        assert_eq!(default("b"), None);
        assert_eq!(default("c"), Some(json!(3)));
        assert_eq!(default("d"), Some(json!("y")));
        let b = read.setting("b").unwrap();
        assert_eq!((b.description(), b.is_required()), (Some("Words."), true));
    }

    #[test]
    fn one_bad_entry_hides_no_other_and_says_what_is_wrong() {
        let read = parse(json!([
            {"key": "good", "type": "switch", "title": "Good"},
            {"key": "rows", "type": "slider", "title": "Rows"},
            3,
            {"key": "good", "type": "text", "title": "Again"},
            {"key": "fine", "type": "text", "title": "Fine"},
        ]));
        let keys: Vec<&str> = read.settings().iter().map(PluginSetting::key).collect();
        assert_eq!(keys, ["good", "fine"]);
        assert_eq!(
            read.problems(),
            [
                "“Rows” cannot be shown: this Proofread does not know its type.",
                "Setting 3 cannot be shown: it is not a JSON object.",
                "“Again” cannot be shown: another setting has the same key.",
            ]
        );
    }

    #[test]
    fn what_a_type_needs_is_asked_for() {
        for (setting, why) in [
            (json!({"type": "text", "title": "T"}), "no key"),
            (json!({"key": "Up", "type": "text", "title": "T"}), "a to z"),
            (
                json!({"key": "a.b", "type": "text", "title": "T"}),
                "a to z",
            ),
            (
                json!({"key": "../x", "type": "secret", "title": "T"}),
                "a to z",
            ),
            (json!({"key": "a", "type": "text"}), "no title"),
            (json!({"key": "a", "title": "T"}), "no type"),
            (
                json!({"key": "a", "type": "text", "title": "a\nb"}),
                "line break",
            ),
            (
                json!({"key": "a", "type": "text", "title": "a\u{202e}b"}),
                "cannot be seen",
            ),
            (
                json!({"key": "a", "type": "text", "title": "x".repeat(81)}),
                "longer than 80",
            ),
            (
                json!({"key": "a", "type": "number", "title": "T", "min": 0, "max": 2}),
                "\"step\"",
            ),
            (
                json!({"key": "a", "type": "number", "title": "T", "min": 2, "max": 2, "step": 1}),
                "\"max\" is not more",
            ),
            (
                json!({"key": "a", "type": "number", "title": "T", "min": 0, "max": 2, "step": 0}),
                "\"step\" does not fit",
            ),
            (
                json!({"key": "a", "type": "choice", "title": "T"}),
                "no options",
            ),
            (
                json!({"key": "a", "type": "choice", "title": "T", "options": [{"value": "x"}]}),
                "no title",
            ),
            (
                json!({"key": "a", "type": "secret", "title": "T", "default": "x"}),
                "no default",
            ),
            (
                json!({"key": "a", "type": "switch", "title": "T", "default": "x"}),
                "its default",
            ),
            (
                json!({"key": "a", "type": "folder", "title": "T", "default": "x"}),
                "its default",
            ),
            (
                json!({"key": "a", "type": "text", "title": "T", "required": 1}),
                "\"required\"",
            ),
        ] {
            let said = refused(setting.clone());
            assert!(said.contains(why), "{setting}: {said}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_has_no_settings_and_says_so() {
        for (source, why) in [
            ("{", "is not a JSON object"),
            ("[]", "is not a JSON object"),
            (r#"{"settings": []}"#, "has no version"),
            (r#"{"version": 2, "settings": []}"#, "newer Proofread"),
            (r#"{"version": 1, "settings": {}}"#, "list of settings"),
        ] {
            let read = PluginSettings::parse(source);
            assert!(read.settings().is_empty(), "{source}");
            assert!(read.problems()[0].contains(why), "{:?}", read.problems());
        }
        assert_eq!(
            PluginSettings::parse(r#"{"version": 1, "later": 1}"#),
            PluginSettings::default()
        );
    }

    #[test]
    fn more_settings_than_fit_are_told_of() {
        let many: Vec<Value> = (0..=MAX_PLUGIN_SETTINGS)
            .map(|at| json!({"key": format!("k{at}"), "type": "text", "title": "T"}))
            .collect();
        let read = parse(many.into());
        assert_eq!(read.settings().len(), MAX_PLUGIN_SETTINGS);
        assert!(read.problems()[0].contains("only the first 32"));
    }

    #[test]
    fn a_number_steps_to_the_ends_and_no_further() {
        let setting = one(json!({"key": "a", "type": "number", "title": "T",
            "min": 0, "max": 1, "step": 0.3, "unit": "s"}));
        let SettingKind::Number(range) = setting.kind() else {
            panic!("{setting:?}");
        };
        let mut seen = vec![];
        let mut at = None;
        while let Some(next) = range.step(at, true) {
            seen.push(range.words(next));
            at = Some(next);
        }
        assert_eq!(seen, ["0 s", "0.3 s", "0.6 s", "0.9 s", "1 s"]);
        assert_eq!(range.step(Some(0.0), false), None);
        assert_eq!(range.step(Some(1.0), false), Some(0.9));
        assert_eq!(range.step(Some(0.9), false), Some(0.6));
    }

    #[test]
    fn a_number_is_on_a_step_or_at_an_end() {
        let setting = one(json!({"key": "a", "type": "number", "title": "T",
            "min": 0, "max": 1, "step": 0.3}));
        let SettingKind::Number(range) = setting.kind() else {
            panic!("{setting:?}");
        };
        for (typed, nearest) in [
            (0.1, 0.),
            (0.4, 0.3),
            (0.93, 0.9),
            (0.97, 1.),
            (7., 1.),
            (-7., 0.),
        ] {
            assert_eq!(range.nearest(typed), nearest, "{typed}");
            assert!(setting.accepts(&json!(nearest)), "{nearest}");
            assert!(!setting.accepts(&json!(typed)), "{typed}");
        }
        assert!(setting.accepts(&json!(0.1 + 0.2)), "0.30000000000000004");
        assert!(!setting.accepts(&json!("1")));
        assert!(
            refused(json!({"key": "a", "type": "number", "title": "T",
                "min": 0, "max": 9, "step": 1, "default": 1.5}))
            .contains("its default")
        );
    }
}
