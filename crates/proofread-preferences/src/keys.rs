use proofread_coverage::CoverageMode;
use serde_json::Value;

/// Longer than any font, plugin or folder name somebody would give.
const MAX_TEXT: usize = 4096;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

pub static THEME: Key<Theme> = Key {
    name: "theme",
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
    name: "interface_size",
    default: || 100,
    read: |value| percent(value, 80, 200),
    write: |size| (*size).into(),
};

pub static CODE_FONT: Key<String> = Key {
    name: "code_font",
    default: || "JetBrains Mono".to_owned(),
    read: text,
    write: |font| font.as_str().into(),
};

/// The sizes of code offered, in percent of the interface's.
pub const CODE_SIZES: [u16; 8] = [80, 90, 100, 110, 120, 130, 140, 150];

pub static CODE_SIZE: Key<u16> = Key {
    name: "code_size",
    default: || 100,
    read: |value| percent(value, CODE_SIZES[0], CODE_SIZES[CODE_SIZES.len() - 1]),
    write: |size| (*size).into(),
};

pub static WRAP_LINES: Key<bool> = Key {
    name: "wrap_lines",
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
    name: "unchanged_lines",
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

pub static CHECK_PULL_REQUESTS: Key<bool> = Key {
    name: "check_pull_requests",
    default: || true,
    read: Value::as_bool,
    write: |check| (*check).into(),
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FinishOn {
    #[default]
    GitHub,
    Handoff,
}

pub static FINISH_ON: Key<FinishOn> = Key {
    name: "finish_on",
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
    name: "handoff_format",
    default: || None,
    read: |value| text(value).map(Some),
    write: |format| format.as_deref().into(),
};

/// `~` is the home folder.
pub static HANDOFF_FOLDER: Key<String> = Key {
    name: "handoff_folder",
    default: || "~".to_owned(),
    read: text,
    write: |folder| folder.as_str().into(),
};

/// A key that is not listed here is never read from a file. `version`,
/// `managed_by` and `plugins` are taken by the documents themselves.
pub(crate) static KEYS: &[&dyn Known] = &[
    &THEME,
    &INTERFACE_SIZE,
    &CODE_FONT,
    &CODE_SIZE,
    &WRAP_LINES,
    &COVERAGE,
    &UNCHANGED_LINES,
    &CHECK_PULL_REQUESTS,
    &FINISH_ON,
    &HANDOFF_FORMAT,
    &HANDOFF_FOLDER,
];

fn percent(value: &Value, least: u16, most: u16) -> Option<u16> {
    let value = u16::try_from(value.as_u64()?).ok()?;
    (least..=most).contains(&value).then_some(value)
}

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    let usable = !text.is_empty() && text.len() <= MAX_TEXT && !text.chars().any(char::is_control);
    usable.then(|| text.to_owned())
}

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
