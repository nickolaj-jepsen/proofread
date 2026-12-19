use std::collections::BTreeMap;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};

use proofread_atomic_file::{DOCUMENT_MAX_BYTES, read_text, replace_keeping_permissions};
use serde_json::{Map, Value};

use crate::keys::{KEYS, Name, declared_plugins, plugin_values, text, write_value};

const VERSION: u64 = 1;

const NIX_STORE: &str = "/nix/store";

/// More links in a row than any system follows.
const MAX_LINKS: usize = 40;

pub(crate) type Values = BTreeMap<Name, Value>;

/// `None` removes the key.
pub(crate) type Changes = BTreeMap<Name, Option<Value>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    preferences: PathBuf,
    managed: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    path: PathBuf,
    why: String,
}

impl Problem {
    fn new(path: &Path, why: impl Into<String>) -> Self {
        Self {
            path: path.to_path_buf(),
            why: why.into(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        write!(formatter, "{} {}", name.to_string_lossy(), self.why)
    }
}

impl std::error::Error for Problem {}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Managed {
    pub(crate) is_there: bool,
    pub(crate) by: Option<String>,
    pub(crate) values: Values,
    pub(crate) plugins: BTreeMap<String, DeclaredPlugin>,
}

/// What only `managed.json` can say of a plugin, as it is written there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeclaredPlugin {
    /// The folder it was installed from. A plugin that is this folder counts
    /// as approved.
    pub folder: Option<PathBuf>,
    /// Where the secrets are that it asks for, by the keys of their settings.
    /// Empty for what is not text.
    pub secret_files: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct Reading {
    pub(crate) preferences: Result<Values, Problem>,
    pub(crate) managed: Result<Managed, Problem>,
    pub(crate) read_only: bool,
}

impl Files {
    pub fn in_directory(directory: &Path) -> Self {
        Self {
            preferences: directory.join("preferences.json"),
            managed: directory.join("managed.json"),
        }
    }

    /// What a person's own choices are saved in.
    pub fn preferences(&self) -> &Path {
        &self.preferences
    }

    pub fn read(&self) -> Reading {
        Reading {
            read_only: writable_target(&self.preferences).is_err_and(|error| is_read_only(&error)),
            preferences: document(&self.preferences).map(|document| known_values(&document)),
            managed: found(&self.managed).map(|document| {
                let is_there = document.is_some();
                let document = document.unwrap_or_default();
                Managed {
                    is_there,
                    by: document.get("managed_by").and_then(text),
                    values: known_values(&document),
                    plugins: declared_plugins(&document),
                }
            }),
        }
    }

    pub(crate) fn save(&self, changes: Changes) -> Save {
        Save {
            path: self.preferences.clone(),
            changes,
        }
    }
}

#[derive(Debug)]
pub struct Save {
    path: PathBuf,
    changes: Changes,
}

#[derive(Debug)]
pub struct Written(pub(crate) Outcome);

#[derive(Debug)]
pub(crate) enum Outcome {
    Saved(Values),
    /// What the file says now, if it can be read.
    ReadOnly(Option<Values>),
    Failed(Problem),
}

impl Save {
    pub fn run(self) -> Written {
        Written(self.outcome())
    }

    fn outcome(self) -> Outcome {
        // Read again: another process may have saved since.
        let found = document(&self.path);
        let failed = |error: Error| {
            Outcome::Failed(Problem::new(
                &self.path,
                format!("could not be saved: {error}"),
            ))
        };
        let target = match writable_target(&self.path) {
            Ok(target) => target,
            Err(error) if is_read_only(&error) => {
                return Outcome::ReadOnly(found.ok().map(|document| known_values(&document)));
            }
            Err(error) => return failed(error),
        };
        let before = match found {
            Ok(document) => document,
            Err(problem) => return Outcome::Failed(problem),
        };
        let mut after = before.clone();
        for (name, value) in self.changes {
            if value.is_some() {
                after.entry("version").or_insert_with(|| VERSION.into());
            }
            write_value(&mut after, &name, value);
        }
        if after == before {
            return Outcome::Saved(known_values(&after));
        }
        let saved = serde_json::to_string_pretty(&after)
            .map_err(Error::other)
            .and_then(|text| replace_keeping_permissions(&target, format!("{text}\n").as_bytes()));
        match saved {
            Ok(()) => Outcome::Saved(known_values(&after)),
            Err(error) if is_read_only(&error) => Outcome::ReadOnly(Some(known_values(&before))),
            Err(error) => failed(error),
        }
    }
}

/// A missing document is an empty one.
fn document(path: &Path) -> Result<Map<String, Value>, Problem> {
    found(path).map(Option::unwrap_or_default)
}

fn found(path: &Path) -> Result<Option<Map<String, Value>>, Problem> {
    let text = match read_text(path, DOCUMENT_MAX_BYTES) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(None),
        Err(error) => return Err(Problem::new(path, format!("cannot be read: {error}"))),
    };
    let document = match serde_json::from_str(&text) {
        Ok(Value::Object(document)) => document,
        Ok(_) => return Err(Problem::new(path, "is not a JSON object")),
        Err(error) => return Err(Problem::new(path, format!("is not valid JSON: {error}"))),
    };
    match document.get("version") {
        Some(version) if version.as_u64() == Some(VERSION) => Ok(Some(document)),
        Some(version) => Err(Problem::new(
            path,
            format!("has version {version}, and this build reads version {VERSION}"),
        )),
        None => Err(Problem::new(
            path,
            format!("has no version; it should say \"version\": {VERSION}"),
        )),
    }
}

/// A value its key does not accept is as good as absent, and stays in the file.
fn known_values(document: &Map<String, Value>) -> Values {
    KEYS.iter()
        .filter_map(|key| {
            let value = document.get(key.name())?;
            key.accepts(value)
                .then(|| (Name::Own(key.name()), value.clone()))
        })
        .chain(plugin_values(document))
        .collect()
}

fn is_read_only(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
    )
}

/// Where a save goes: the file at the end of the links, since replacing the
/// link itself would cut it off from what it points to.
fn writable_target(path: &Path) -> std::io::Result<PathBuf> {
    let mut target = path.to_path_buf();
    let mut links = 0;
    while let Ok(next) = std::fs::read_link(&target) {
        links += 1;
        if links > MAX_LINKS {
            return Err(Error::other("too many symbolic links"));
        }
        target = match target.parent() {
            Some(parent) => parent.join(next),
            None => next,
        };
    }
    let directory = target
        .parent()
        .and_then(|parent| parent.canonicalize().ok());
    if target.starts_with(NIX_STORE)
        || directory.is_some_and(|directory| directory.starts_with(NIX_STORE))
    {
        return Err(ErrorKind::ReadOnlyFilesystem.into());
    }
    // The new file is written beside the old one first.
    let closed = |directory: &Path| {
        std::fs::metadata(directory).is_ok_and(|found| found.permissions().readonly())
    };
    if target.parent().is_some_and(closed) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    // A rename into a writable directory would replace a write-protected file.
    match std::fs::OpenOptions::new().write(true).open(&target) {
        Ok(_) => Ok(target),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(target),
        Err(error) => Err(error),
    }
}
