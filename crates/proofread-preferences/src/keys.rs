use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use proofread_coverage::CoverageMode;
use serde_json::{Map, Value};

use crate::files::DeclaredPlugin;

/// Longer than any font, plugin or folder name somebody would give.
const MAX_TEXT: usize = 4096;

/// Every whole number up to here is one that JSON and a plugin read alike.
pub(crate) const MAX_NUMBER: f64 = 9_007_199_254_740_991.0;

/// Where a value stands in a document.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Name {
    Own(&'static str),
    PluginOn(String),
    /// Everything chosen on a plugin's page. It sorts before the settings in
    /// it, so a value written after they were all taken out stays.
    PluginSettings(String),
    PluginSetting(String, String),
}

impl fmt::Display for Name {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Own(name) => formatter.write_str(name),
            Self::PluginOn(id) => write!(formatter, "{PLUGINS}.{id}.{PLUGIN_ON}"),
            Self::PluginSettings(id) => write!(formatter, "{PLUGINS}.{id}.{PLUGIN_SETTINGS}"),
            Self::PluginSetting(id, key) => {
                write!(formatter, "{PLUGINS}.{id}.{PLUGIN_SETTINGS}.{key}")
            }
        }
    }
}

pub struct Key<T: 'static> {
    pub(crate) name: Name,
    pub(crate) default: fn() -> T,
    pub(crate) read: fn(&Value) -> Option<T>,
    pub(crate) write: fn(&T) -> Value,
}

impl<T> Clone for Key<T> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            ..*self
        }
    }
}

pub static COVERAGE: Key<CoverageMode> = Key {
    name: Name::Own("coverage"),
    default: CoverageMode::default,
    read: |value| CoverageMode::from_token(value.as_str()?),
    write: |mode| mode.token().into(),
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

pub static THEME: Key<Theme> = Key {
    name: Name::Own("theme"),
    default: Theme::default,
    read: |value| match value.as_str()? {
        "system" => Some(Theme::System),
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    },
    write: |theme| {
        match theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
        .into()
    },
};

/// In percent.
pub static INTERFACE_SIZE: Key<u16> = Key {
    name: Name::Own("interface_size"),
    default: || 100,
    read: |value| percent(value, 80, 200),
    write: |size| (*size).into(),
};

pub static CODE_FONT: Key<String> = Key {
    name: Name::Own("code_font"),
    default: || "JetBrains Mono".to_owned(),
    read: text,
    write: |font| font.as_str().into(),
};

/// The sizes of code offered, in percent of the interface's.
pub const CODE_SIZES: [u16; 8] = [80, 90, 100, 110, 120, 130, 140, 150];

pub static CODE_SIZE: Key<u16> = Key {
    name: Name::Own("code_size"),
    default: || 100,
    read: |value| percent(value, CODE_SIZES[0], CODE_SIZES[CODE_SIZES.len() - 1]),
    write: |size| (*size).into(),
};

pub static WRAP_LINES: Key<bool> = Key {
    name: Name::Own("wrap_lines"),
    default: || true,
    read: Value::as_bool,
    write: |wrap| (*wrap).into(),
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnchangedLines {
    #[default]
    Three,
    Ten,
    TwentyFive,
    WholeFile,
}

impl UnchangedLines {
    pub const ALL: [Self; 4] = [Self::Three, Self::Ten, Self::TwentyFive, Self::WholeFile];

    /// `None` is every line.
    pub fn count(self) -> Option<usize> {
        match self {
            Self::Three => Some(3),
            Self::Ten => Some(10),
            Self::TwentyFive => Some(25),
            Self::WholeFile => None,
        }
    }
}

const WHOLE_FILE: &str = "whole_file";

pub static UNCHANGED_LINES: Key<UnchangedLines> = Key {
    name: Name::Own("unchanged_lines"),
    default: UnchangedLines::default,
    read: |value| {
        let count = match value.as_str() {
            Some(WHOLE_FILE) => None,
            Some(_) => return None,
            None => Some(usize::try_from(value.as_u64()?).ok()?),
        };
        UnchangedLines::ALL
            .into_iter()
            .find(|lines| lines.count() == count)
    },
    write: |lines| match lines.count() {
        Some(count) => count.into(),
        None => WHOLE_FILE.into(),
    },
};

pub static NOTIFY_REVIEW_REQUESTS: Key<bool> = notice("notify_review_requests");
pub static NOTIFY_PULL_REQUEST: Key<bool> = notice("notify_pull_request");
pub static NOTIFY_BRANCH: Key<bool> = notice("notify_branch");
pub static NOTIFY_RUNS: Key<bool> = notice("notify_runs");

const fn notice(name: &'static str) -> Key<bool> {
    Key {
        name: Name::Own(name),
        default: || false,
        read: Value::as_bool,
        write: |is_on| (*is_on).into(),
    }
}

pub static CHECK_PULL_REQUESTS: Key<bool> = Key {
    name: Name::Own("check_pull_requests"),
    default: || true,
    read: Value::as_bool,
    write: |check| (*check).into(),
};

/// Which files start collapsed, besides the well-known ones: a pattern a line.
/// As they were written. The one who uses them says what is wrong with them.
pub static GENERATED_FILES: Key<Vec<String>> = Key {
    name: Name::Own("generated_files"),
    default: Vec::new,
    read: |value| {
        let lines = value.as_array()?.iter();
        lines.map(|line| line.as_str().map(str::to_owned)).collect()
    },
    write: |lines| lines.as_slice().into(),
};

/// The editor that files are opened in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorChoice {
    VsCode,
    VsCodium,
    Zed,
    Idea,
    /// What [`EDITOR_COMMAND`] says.
    Command,
}

impl EditorChoice {
    pub const ALL: [Self; 5] = [
        Self::VsCode,
        Self::VsCodium,
        Self::Zed,
        Self::Idea,
        Self::Command,
    ];

    pub fn token(self) -> &'static str {
        match self {
            Self::VsCode => "vscode",
            Self::VsCodium => "vscodium",
            Self::Zed => "zed",
            Self::Idea => "idea",
            Self::Command => "command",
        }
    }
}

/// Without one nothing is started: none is guessed.
pub static EDITOR: Key<Option<EditorChoice>> = Key {
    name: Name::Own("editor"),
    default: || None,
    read: |value| {
        let token = value.as_str()?;
        let mut all = EditorChoice::ALL.into_iter();
        all.find(|editor| editor.token() == token).map(Some)
    },
    write: |editor| editor.map(EditorChoice::token).into(),
};

/// As it was written. The one who starts it says what is wrong with it.
pub static EDITOR_COMMAND: Key<Option<String>> = Key {
    name: Name::Own("editor_command"),
    default: || None,
    read: |value| text(value).map(Some),
    write: |command| command.as_deref().into(),
};

static LANGUAGE_SERVER_RUST: Key<Option<String>> = server("language_server_rust");
static LANGUAGE_SERVER_TYPESCRIPT: Key<Option<String>> = server("language_server_typescript");
static LANGUAGE_SERVER_PYTHON: Key<Option<String>> = server("language_server_python");
static LANGUAGE_SERVER_GO: Key<Option<String>> = server("language_server_go");

/// A path that is not a full one would be another program for each place that
/// Proofread is started from, so it is none.
const fn server(name: &'static str) -> Key<Option<String>> {
    Key {
        name: Name::Own(name),
        default: || None,
        read: |value| {
            text(value)
                .filter(|path| Path::new(path).is_absolute())
                .map(Some)
        },
        write: |path| path.as_deref().into(),
    }
}

/// The full path of the program that reads the code of a language, by the name
/// the language has in settings: `rust`, `typescript`, `python` or `go`.
/// Without one a program is looked for.
///
/// # Panics
///
/// For any other name.
pub fn language_server(token: &str) -> Key<Option<String>> {
    match token {
        "rust" => LANGUAGE_SERVER_RUST.clone(),
        "typescript" => LANGUAGE_SERVER_TYPESCRIPT.clone(),
        "python" => LANGUAGE_SERVER_PYTHON.clone(),
        "go" => LANGUAGE_SERVER_GO.clone(),
        _ => panic!("{token} is no language with a server"),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FinishOn {
    #[default]
    GitHub,
    Handoff,
}

pub static FINISH_ON: Key<FinishOn> = Key {
    name: Name::Own("finish_on"),
    default: FinishOn::default,
    read: |value| match value.as_str()? {
        "github" => Some(FinishOn::GitHub),
        "handoff" => Some(FinishOn::Handoff),
        _ => None,
    },
    write: |start| {
        match start {
            FinishOn::GitHub => "github",
            FinishOn::Handoff => "handoff",
        }
        .into()
    },
};

/// A format's id. Without one the first that is there is used.
pub static HANDOFF_FORMAT: Key<Option<String>> = Key {
    name: Name::Own("handoff_format"),
    default: || None,
    read: |value| text(value).map(Some),
    write: |format| format.as_deref().into(),
};

/// `~` is the home folder.
pub static HANDOFF_FOLDER: Key<String> = Key {
    name: Name::Own("handoff_folder"),
    default: || "~".to_owned(),
    read: text,
    write: |folder| folder.as_str().into(),
};

const PLUGINS: &str = "plugins";
const PLUGIN_ON: &str = "on";
const PLUGIN_SETTINGS: &str = "settings";
const PLUGIN_FOLDER: &str = "folder";
const PLUGIN_SECRET_FILES: &str = "secret_files";

/// Whether a plugin runs: `plugins.<id>.on` in a document.
pub fn plugin_on(id: &str) -> Key<bool> {
    Key {
        name: Name::PluginOn(id.to_owned()),
        default: || true,
        read: Value::as_bool,
        write: |on| (*on).into(),
    }
}

/// `plugins.<id>.settings.<key>` in a document, for a setting the plugin
/// declares as a switch.
pub fn plugin_switch(id: &str, key: &str) -> Key<bool> {
    Key {
        name: Name::PluginSetting(id.to_owned(), key.to_owned()),
        default: || false,
        read: Value::as_bool,
        write: |on| (*on).into(),
    }
}

/// For a text, a choice or a folder. `None` is a setting with no value.
pub fn plugin_text(id: &str, key: &str) -> Key<Option<String>> {
    Key {
        name: Name::PluginSetting(id.to_owned(), key.to_owned()),
        default: || None,
        read: |value| value.as_str().map(|text| Some(text.to_owned())),
        write: |text| text.as_deref().into(),
    }
}

pub fn plugin_number(id: &str, key: &str) -> Key<Option<f64>> {
    Key {
        name: Name::PluginSetting(id.to_owned(), key.to_owned()),
        default: || None,
        read: |value| value.as_f64().map(Some),
        write: |number| number.map_or(Value::Null, number_value),
    }
}

/// What the document says of every plugin. One bad entry hides no other, and a
/// setting is taken as it is: only the plugin's declaration tells what is good.
pub(crate) fn plugin_values(document: &Map<String, Value>) -> impl Iterator<Item = (Name, Value)> {
    document
        .get(PLUGINS)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .flat_map(|(id, plugin)| {
            let on = plugin
                .get(PLUGIN_ON)
                .filter(|on| on.is_boolean())
                .map(|on| (Name::PluginOn(id.clone()), on.clone()));
            let settings = plugin
                .get(PLUGIN_SETTINGS)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(key, value)| {
                    let value = match value {
                        Value::Number(number) => {
                            number.as_f64().map_or_else(|| value.clone(), number_value)
                        }
                        value => value.clone(),
                    };
                    (Name::PluginSetting(id.clone(), key.clone()), value)
                });
            on.into_iter().chain(settings)
        })
}

/// Read from `managed.json` alone. A folder that is no full path would be
/// another one for each place that Proofread is started from, so it is none.
pub(crate) fn declared_plugins(document: &Map<String, Value>) -> BTreeMap<String, DeclaredPlugin> {
    let plugins = document.get(PLUGINS).and_then(Value::as_object);
    let declared = plugins.into_iter().flatten().map(|(id, plugin)| {
        let folder = plugin.get(PLUGIN_FOLDER).and_then(Value::as_str);
        let files = plugin.get(PLUGIN_SECRET_FILES).and_then(Value::as_object);
        let files = files.into_iter().flatten().map(|(key, file)| {
            let file = file.as_str().unwrap_or_default();
            (key.clone(), file.to_owned())
        });
        let declared = DeclaredPlugin {
            folder: folder
                .map(Path::new)
                .filter(|folder| folder.is_absolute())
                .map(Path::to_path_buf),
            secret_files: files.collect(),
        };
        (id.clone(), declared)
    });
    declared
        .filter(|(_, declared)| *declared != DeclaredPlugin::default())
        .collect()
}

/// The keys that lead to a value, and its own.
fn path(name: &Name) -> (Vec<&str>, &str) {
    match name {
        Name::Own(name) => (Vec::new(), name),
        Name::PluginOn(id) => (vec![PLUGINS, id], PLUGIN_ON),
        Name::PluginSettings(id) => (vec![PLUGINS, id], PLUGIN_SETTINGS),
        Name::PluginSetting(id, key) => (vec![PLUGINS, id, PLUGIN_SETTINGS], key),
    }
}

/// `None` removes the value, and what held nothing else.
pub(crate) fn write_value(document: &mut Map<String, Value>, name: &Name, value: Option<Value>) {
    let (holders, name) = path(name);
    match value {
        Some(value) => {
            let holder = holders.into_iter().fold(document, object_at);
            holder.insert(name.to_owned(), value);
        }
        None => remove_value(document, &holders, name),
    }
}

fn remove_value(document: &mut Map<String, Value>, holders: &[&str], name: &str) {
    let Some((first, rest)) = holders.split_first() else {
        document.shift_remove(name);
        return;
    };
    let Some(holder) = document.get_mut(*first).and_then(Value::as_object_mut) else {
        return;
    };
    remove_value(holder, rest, name);
    if holder.is_empty() {
        document.shift_remove(*first);
    }
}

/// Something else in its place is as good as absent.
fn object_at<'a>(holder: &'a mut Map<String, Value>, name: &str) -> &'a mut Map<String, Value> {
    let held = holder.entry(name).or_insert_with(|| Value::Null);
    if !held.is_object() {
        *held = Value::Object(Map::new());
    }
    held.as_object_mut().expect("an object was put there")
}

/// Besides these only what the plugins have is read from a file. `version` and
/// `managed_by` are taken by the documents themselves.
pub(crate) static KEYS: &[&dyn Known] = &[
    &THEME,
    &INTERFACE_SIZE,
    &CODE_FONT,
    &CODE_SIZE,
    &WRAP_LINES,
    &COVERAGE,
    &UNCHANGED_LINES,
    &GENERATED_FILES,
    &EDITOR,
    &EDITOR_COMMAND,
    &LANGUAGE_SERVER_RUST,
    &LANGUAGE_SERVER_TYPESCRIPT,
    &LANGUAGE_SERVER_PYTHON,
    &LANGUAGE_SERVER_GO,
    &CHECK_PULL_REQUESTS,
    &FINISH_ON,
    &HANDOFF_FORMAT,
    &HANDOFF_FOLDER,
    &NOTIFY_REVIEW_REQUESTS,
    &NOTIFY_PULL_REQUEST,
    &NOTIFY_BRANCH,
    &NOTIFY_RUNS,
];

fn percent(value: &Value, least: u16, most: u16) -> Option<u16> {
    let value = u16::try_from(value.as_u64()?).ok()?;
    (least..=most).contains(&value).then_some(value)
}

pub(crate) fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    let usable = !text.is_empty() && text.len() <= MAX_TEXT && !text.chars().any(char::is_control);
    usable.then(|| text.to_owned())
}

/// `3.0` is written and compared as `3`.
pub(crate) fn number_value(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() <= MAX_NUMBER {
        (number as i64).into()
    } else {
        number.into()
    }
}

pub(crate) trait Known: Sync {
    fn name(&self) -> &'static str;
    fn accepts(&self, value: &Value) -> bool;
    fn default_value(&self) -> Value;
}

impl<T: 'static> Known for Key<T> {
    fn name(&self) -> &'static str {
        match self.name {
            Name::Own(name) => name,
            _ => unreachable!("KEYS holds no plugin's"),
        }
    }

    fn accepts(&self, value: &Value) -> bool {
        (self.read)(value).is_some()
    }

    fn default_value(&self) -> Value {
        (self.write)(&(self.default)())
    }
}

/// A plugin's setting has the default its declaration gives it.
pub(crate) fn default_value(name: &Name) -> Value {
    match name {
        Name::Own(name) => KEYS
            .iter()
            .find(|key| key.name() == *name)
            .map_or(Value::Null, |key| key.default_value()),
        Name::PluginOn(id) => plugin_on(id).default_value(),
        Name::PluginSettings(_) | Name::PluginSetting(..) => Value::Null,
    }
}
