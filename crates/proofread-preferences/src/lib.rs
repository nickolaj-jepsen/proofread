mod files;
mod keys;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde_json::Value;

use files::{Changes, Managed, Outcome, Values};
pub use files::{Files, Problem, Reading, Save, Written};
use keys::Name;
pub use keys::{
    CHECK_PULL_REQUESTS, CODE_FONT, CODE_SIZE, CODE_SIZES, COVERAGE, FINISH_ON, FinishOn,
    HANDOFF_FOLDER, HANDOFF_FORMAT, INTERFACE_SIZE, Key, THEME, Theme, UNCHANGED_LINES,
    UnchangedLines, WRAP_LINES, plugin_on,
};

/// The layers of every setting, highest first: a change that lasts until
/// restart, `managed.json`, `preferences.json`, the built-in default.
///
/// It never touches the disk after [`Preferences::open`]: the caller runs
/// [`Files::read`] and [`Save::run`] where they do not block, and hands the
/// answer back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preferences {
    files: Option<Files>,
    saved: Values,
    saved_problem: Option<Problem>,
    saved_is_read_only: bool,
    managed: Managed,
    managed_problem: Option<Problem>,
    unsaved: Changes,
    saving: Option<Changes>,
    until_restart: BTreeMap<Name, UntilRestart>,
}

#[derive(Clone, Debug, PartialEq)]
struct UntilRestart {
    value: Value,
    over: Declared,
}

/// What a file said when the change was made; the change stands while it still
/// says so.
#[derive(Clone, Debug, PartialEq)]
enum Declared {
    Managed(Value),
    Saved(Option<Value>),
}

/// Where a change to a setting goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeping {
    /// Into `preferences.json`.
    Saved,
    /// Nowhere, until restart: `managed.json` declares the setting.
    Managed,
    /// Nowhere, until restart: `preferences.json` cannot be written.
    ReadOnly {
        /// Whether the file gives the setting a value.
        declared: bool,
    },
    /// Nowhere, until restart: there are no files.
    Nowhere,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Standing<T> {
    pub keeping: Keeping,
    /// What runs without the change this session made: the value of a file, or
    /// the default.
    pub declared: T,
    /// Whether [`Preferences::reset`] would change what runs.
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    pub key: String,
    pub declared: Value,
    pub running: Value,
}

impl Preferences {
    /// Without files nothing is read, and every change lasts until restart.
    pub fn open(files: Option<Files>) -> Self {
        let reading = files.as_ref().map(Files::read);
        let mut preferences = Self {
            files,
            ..Self::default()
        };
        if let Some(reading) = reading {
            preferences.reload(reading);
        }
        preferences
    }

    pub fn files(&self) -> Option<&Files> {
        self.files.as_ref()
    }

    pub fn get<T>(&self, key: &Key<T>) -> T {
        self.running(&key.name)
            .and_then(key.read)
            .unwrap_or_else(key.default)
    }

    /// A value that is to be saved is in [`Preferences::next_save`] afterwards.
    pub fn set<T>(&mut self, key: &Key<T>, value: &T) {
        let value = (key.write)(value);
        let name = &key.name;
        let on_its_way = self.on_its_way(name);
        let is_saving = on_its_way.is_some();
        let below = on_its_way.unwrap_or_else(|| self.declared_value(name));
        if is_value(name, below, &value) {
            if !is_saving {
                self.until_restart.remove(name);
            }
            return;
        }
        if self.files.is_none() || self.is_managed(key) {
            let over = self.declared(name);
            self.until_restart
                .insert(name.clone(), UntilRestart { value, over });
        } else {
            self.unsaved.insert(name.clone(), Some(value));
        }
    }

    /// Back to what the files declare, or, for a saved value, to the default.
    pub fn reset<T>(&mut self, key: &Key<T>) {
        let undone =
            self.on_its_way(&key.name).is_none() && self.until_restart.remove(&key.name).is_some();
        if !undone && self.files.is_some() && !self.is_managed(key) {
            self.unsaved.insert(key.name.clone(), None);
        }
    }

    pub fn standing<T>(&self, key: &Key<T>) -> Standing<T> {
        let name = &key.name;
        let declared = self.declared_value(name);
        let keeping = if self.is_managed(key) {
            Keeping::Managed
        } else if self.files.is_none() {
            Keeping::Nowhere
        } else if self.saved_is_read_only || self.until_restart.contains_key(name) {
            Keeping::ReadOnly {
                declared: declared.is_some(),
            }
        } else {
            Keeping::Saved
        };
        let running = (key.write)(&self.get(key));
        Standing {
            keeping,
            changed: match keeping {
                Keeping::Saved => !is_value(name, None, &running),
                _ => !is_value(name, declared, &running),
            },
            declared: declared.and_then(key.read).unwrap_or_else(key.default),
        }
    }

    pub fn is_managed<T>(&self, key: &Key<T>) -> bool {
        self.managed.values.contains_key(&key.name)
    }

    /// The tool that wrote `managed.json`, if it says.
    pub fn managed_by(&self) -> Option<&str> {
        self.managed.by.as_deref()
    }

    pub fn problems(&self) -> impl Iterator<Item = &Problem> {
        self.managed_problem.iter().chain(&self.saved_problem)
    }

    /// What runs until restart instead of what a file declares.
    pub fn differences(&self) -> Vec<Difference> {
        self.until_restart
            .iter()
            .filter(|(key, _)| self.on_its_way(key).is_none())
            .map(|(key, change)| Difference {
                key: key.to_string(),
                declared: match &change.over {
                    Declared::Managed(value) | Declared::Saved(Some(value)) => value.clone(),
                    Declared::Saved(None) => keys::default_value(key),
                },
                running: change.value.clone(),
            })
            .collect()
    }

    pub fn is_saving(&self) -> bool {
        self.saving.is_some() || !self.unsaved.is_empty()
    }

    /// One at a time, so an older value cannot replace a newer one on disk.
    pub fn next_save(&mut self) -> Option<Save> {
        if self.saving.is_some() || self.unsaved.is_empty() {
            return None;
        }
        let files = self.files.as_ref()?;
        let changes = std::mem::take(&mut self.unsaved);
        self.saving = Some(changes.clone());
        Some(files.save(changes))
    }

    /// After an error the values are what they were before the change.
    pub fn finish_save(&mut self, written: Written) -> Result<(), Problem> {
        let changes = self.saving.take().unwrap_or_default();
        match written.0 {
            Outcome::Saved(values) => {
                self.saved = values;
                self.saved_problem = None;
                self.saved_is_read_only = false;
                for name in changes.into_keys() {
                    if !self.managed.values.contains_key(&name) {
                        self.until_restart.remove(&name);
                    }
                }
                self.drop_overruled();
            }
            Outcome::ReadOnly(values) => {
                self.saved_is_read_only = true;
                if let Some(values) = values {
                    self.saved = values;
                    self.drop_overruled();
                }
                for (name, value) in changes {
                    if self.managed.values.contains_key(&name) {
                        continue;
                    }
                    self.until_restart.remove(&name);
                    if let Some(value) = value
                        && !is_value(&name, self.declared_value(&name), &value)
                    {
                        let over = self.declared(&name);
                        self.until_restart
                            .insert(name, UntilRestart { value, over });
                    }
                }
            }
            Outcome::Failed(problem) => return Err(problem),
        }
        Ok(())
    }

    /// Returns whether anything is different now. A document that cannot be
    /// read keeps its last good values.
    pub fn reload(&mut self, reading: Reading) -> bool {
        let before = self.clone();
        self.saved_problem = match reading.preferences {
            Ok(values) => {
                self.saved = values;
                None
            }
            Err(problem) => Some(problem),
        };
        self.saved_is_read_only = reading.read_only;
        self.managed_problem = match reading.managed {
            Ok(managed) => {
                self.managed = managed;
                None
            }
            Err(problem) => Some(problem),
        };
        self.drop_overruled();
        *self != before
    }

    fn drop_overruled(&mut self) {
        let mut changes = std::mem::take(&mut self.until_restart);
        changes.retain(|name, change| self.declared(name) == change.over);
        self.until_restart = changes;
    }

    fn declared(&self, name: &str) -> Declared {
        match self.managed.values.get(name) {
            Some(value) => Declared::Managed(value.clone()),
            None => Declared::Saved(self.saved.get(name).cloned()),
        }
    }

    fn declared_value(&self, name: &str) -> Option<&Value> {
        let managed = self.managed.values.get(name);
        managed.or_else(|| self.saved.get(name))
    }

    /// What a save that has not ended makes of the key: a value, or nothing
    /// for a reset. The change until restart under it stays, in case the save
    /// fails.
    fn on_its_way(&self, name: &str) -> Option<Option<&Value>> {
        if self.managed.values.contains_key(name) {
            return None;
        }
        self.unsaved
            .get(name)
            .or_else(|| self.saving.as_ref()?.get(name))
            .map(Option::as_ref)
    }

    fn running(&self, name: &str) -> Option<&Value> {
        self.on_its_way(name).unwrap_or_else(|| {
            self.until_restart
                .get(name)
                .map(|change| &change.value)
                .or_else(|| self.declared_value(name))
        })
    }
}

fn is_value(name: &str, found: Option<&Value>, value: &Value) -> bool {
    match found {
        Some(found) => found == value,
        None => keys::default_value(name) == *value,
    }
}
