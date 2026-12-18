mod files;
mod keys;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde_json::Value;

use files::{Changes, Managed, Outcome, Values};
pub use files::{Files, Problem, Reading, Save, Written};
pub use keys::{COVERAGE, Key};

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
    managed: Managed,
    managed_problem: Option<Problem>,
    unsaved: Changes,
    saving: Option<Changes>,
    until_restart: BTreeMap<&'static str, UntilRestart>,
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

#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    pub key: &'static str,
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
        self.until_restart
            .get(key.name)
            .map(|change| &change.value)
            .or_else(|| self.below(key.name))
            .and_then(key.read)
            .unwrap_or_else(key.default)
    }

    /// A value that is to be saved is in [`Preferences::next_save`] afterwards.
    pub fn set<T>(&mut self, key: &Key<T>, value: &T) {
        let value = (key.write)(value);
        let name = key.name;
        self.until_restart.remove(name);
        if self.is_below(name, &value) {
            return;
        }
        if self.files.is_none() || self.is_managed(key) {
            let over = self.declared(name);
            self.until_restart
                .insert(name, UntilRestart { value, over });
        } else {
            self.unsaved.insert(name, Some(value));
        }
    }

    /// Back to what the files declare, or, for a saved value, to the default.
    pub fn reset<T>(&mut self, key: &Key<T>) {
        let undone = self.until_restart.remove(key.name).is_some();
        if !undone && self.files.is_some() && !self.is_managed(key) {
            self.unsaved.insert(key.name, None);
        }
    }

    pub fn is_managed<T>(&self, key: &Key<T>) -> bool {
        self.managed.values.contains_key(key.name)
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
            .map(|(key, change)| Difference {
                key,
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
                self.drop_overruled();
            }
            Outcome::ReadOnly(values) => {
                if let Some(values) = values {
                    self.saved = values;
                    self.drop_overruled();
                }
                for (name, value) in changes {
                    if let Some(value) = value
                        && !self.unsaved.contains_key(name)
                        && !self.managed.values.contains_key(name)
                        && !self.is_below(name, &value)
                    {
                        let over = self.declared(name);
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

    /// The value under a change until restart.
    fn below(&self, name: &str) -> Option<&Value> {
        if let Some(value) = self.managed.values.get(name) {
            return Some(value);
        }
        let on_its_way = self
            .unsaved
            .get(name)
            .or_else(|| self.saving.as_ref()?.get(name));
        match on_its_way {
            Some(value) => value.as_ref(),
            None => self.saved.get(name),
        }
    }

    fn is_below(&self, name: &str, value: &Value) -> bool {
        match self.below(name) {
            Some(below) => below == value,
            None => keys::default_value(name) == *value,
        }
    }
}
