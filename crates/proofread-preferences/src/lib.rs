mod declaration;
mod files;
mod keys;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde_json::Value;

pub use declaration::{
    MAX_PLUGIN_FILE, NumberRange, PLUGIN_FILE, PluginSetting, PluginSettings, SettingKind,
    SettingOption,
};
use files::{Changes, Managed, Outcome, Values};
pub use files::{DeclaredPlugin, Files, Problem, Reading, Save, Written};
use keys::Name;
pub use keys::{
    CHECK_PULL_REQUESTS, CODE_FONT, CODE_SIZE, CODE_SIZES, COVERAGE, FINISH_ON, FinishOn,
    HANDOFF_FOLDER, HANDOFF_FORMAT, INTERFACE_SIZE, Key, THEME, Theme, UNCHANGED_LINES,
    UnchangedLines, WRAP_LINES, plugin_number, plugin_on, plugin_switch, plugin_text,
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
    plugins: BTreeMap<String, PluginSettings>,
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

    /// Takes up what the plugins declare now: a value in a file counts only
    /// while its plugin's declaration accepts it. Returns whether anything is
    /// different.
    pub fn declare(&mut self, plugins: BTreeMap<String, PluginSettings>) -> bool {
        let is_new = self.plugins != plugins;
        self.plugins = plugins;
        is_new
    }

    fn setting(&self, name: &Name) -> Option<&PluginSetting> {
        match name {
            Name::PluginSetting(id, key) => self.plugins.get(id)?.setting(key),
            _ => None,
        }
    }

    /// The other keys were looked at when their document was read.
    fn accepts(&self, name: &Name, value: &Value) -> bool {
        !matches!(name, Name::PluginSetting(..))
            || self
                .setting(name)
                .is_some_and(|setting| setting.accepts(value))
    }

    fn default_value(&self, name: &Name) -> Value {
        self.setting(name)
            .and_then(PluginSetting::default_value)
            .cloned()
            .unwrap_or_else(|| keys::default_value(name))
    }

    fn default_of<T>(&self, key: &Key<T>) -> T {
        self.setting(&key.name)
            .and_then(PluginSetting::default_value)
            .and_then(key.read)
            .unwrap_or_else(key.default)
    }

    /// The running value of everything the plugin declares that has one, as
    /// it is written in a document.
    pub fn plugin_values(&self, id: &str) -> BTreeMap<String, Value> {
        self.plugins
            .get(id)
            .into_iter()
            .flat_map(PluginSettings::settings)
            .filter_map(|setting| {
                let name = Name::PluginSetting(id.to_owned(), setting.key().to_owned());
                let value = self.running(&name).or(setting.default_value())?;
                Some((setting.key().to_owned(), value.clone()))
            })
            .collect()
    }

    /// Takes everything chosen on a plugin's page out of `preferences.json`,
    /// also what it no longer declares.
    pub fn forget_plugin_settings(&mut self, id: &str) {
        let is_its = |name: &Name| matches!(name, Name::PluginSetting(of, _) if of == id);
        self.unsaved.retain(|name, _| !is_its(name));
        self.until_restart.retain(|name, _| !is_its(name));
        let is_held = self.saved.keys().any(is_its)
            || self
                .saving
                .as_ref()
                .is_some_and(|saving| saving.keys().any(is_its));
        if is_held && self.files.is_some() {
            self.unsaved
                .insert(Name::PluginSettings(id.to_owned()), None);
        }
    }

    /// The keys of what `preferences.json` holds of a plugin's settings, also
    /// those it no longer declares.
    pub fn saved_plugin_settings(&self, id: &str) -> Vec<&str> {
        let saved = self.saved.keys().filter_map(|name| match name {
            Name::PluginSetting(of, key) if of == id => Some(key.as_str()),
            _ => None,
        });
        saved.collect()
    }

    /// Whether `managed.json` gives the setting a value, also one that does not
    /// count.
    pub fn is_in_managed(&self, id: &str, key: &str) -> bool {
        let name = Name::PluginSetting(id.to_owned(), key.to_owned());
        self.managed.values.contains_key(&name)
    }

    /// What `managed.json` says of the plugins besides their settings.
    pub fn declared_plugins(&self) -> &BTreeMap<String, DeclaredPlugin> {
        &self.managed.plugins
    }

    /// Whether there is a `managed.json`, also one that cannot be read.
    pub fn has_managed(&self) -> bool {
        self.managed.is_there || self.managed_problem.is_some()
    }

    /// Whether `managed.json` could be read since the start, so that its last
    /// good values count.
    pub fn is_managed_known(&self) -> bool {
        self.managed.is_there
    }

    pub fn managed_problem(&self) -> Option<&Problem> {
        self.managed_problem.as_ref()
    }

    /// Whether `preferences.json` was found to be one that cannot be written.
    pub fn is_read_only(&self) -> bool {
        self.saved_is_read_only
    }

    pub fn get<T>(&self, key: &Key<T>) -> T {
        self.running(&key.name)
            .and_then(key.read)
            .unwrap_or_else(|| self.default_of(key))
    }

    /// A value that is to be saved is in [`Preferences::next_save`] afterwards.
    pub fn set<T>(&mut self, key: &Key<T>, value: &T) {
        let value = (key.write)(value);
        let name = &key.name;
        let on_its_way = self.on_its_way(name);
        let is_saving = on_its_way.is_some();
        let below = on_its_way.unwrap_or_else(|| self.declared_value(name));
        if self.is_value(name, below, &value) {
            if !is_saving {
                self.until_restart.remove(name);
            }
            return;
        }
        if self.files.is_none() || self.is_managed(&key.name) {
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
        if !undone && self.files.is_some() && !self.is_managed(&key.name) {
            self.unsaved.insert(key.name.clone(), None);
        }
    }

    pub fn standing<T>(&self, key: &Key<T>) -> Standing<T> {
        let name = &key.name;
        let declared = self.declared_value(name);
        let keeping = if self.is_managed(&key.name) {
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
                Keeping::Saved => !self.is_value(name, None, &running),
                _ => !self.is_value(name, declared, &running),
            },
            declared: declared
                .and_then(key.read)
                .unwrap_or_else(|| self.default_of(key)),
        }
    }

    fn is_managed(&self, name: &Name) -> bool {
        self.managed_value(name).is_some()
    }

    fn managed_value(&self, name: &Name) -> Option<&Value> {
        let value = self.managed.values.get(name)?;
        self.accepts(name, value).then_some(value)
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
                    Declared::Saved(None) => self.default_value(key),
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
                    if !self.is_managed(&name) {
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
                    if self.is_managed(&name) {
                        continue;
                    }
                    self.until_restart.remove(&name);
                    if let Some(value) = value
                        && !self.is_value(&name, self.declared_value(&name), &value)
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

    fn declared(&self, name: &Name) -> Declared {
        match self.managed_value(name) {
            Some(value) => Declared::Managed(value.clone()),
            None => Declared::Saved(self.saved_value(name).cloned()),
        }
    }

    fn saved_value(&self, name: &Name) -> Option<&Value> {
        let value = self.saved.get(name)?;
        self.accepts(name, value).then_some(value)
    }

    fn declared_value(&self, name: &Name) -> Option<&Value> {
        self.managed_value(name).or_else(|| self.saved_value(name))
    }

    /// What a save that has not ended makes of the key: a value, or nothing
    /// for a reset. The change until restart under it stays, in case the save
    /// fails.
    fn on_its_way(&self, name: &Name) -> Option<Option<&Value>> {
        if self.is_managed(name) {
            return None;
        }
        let changes = [Some(&self.unsaved), self.saving.as_ref()]
            .into_iter()
            .flatten()
            .find(|changes| changes.contains_key(name) || forgets(changes, name))?;
        Some(
            changes
                .get(name)
                .and_then(Option::as_ref)
                .filter(|value| self.accepts(name, value)),
        )
    }

    fn running(&self, name: &Name) -> Option<&Value> {
        self.on_its_way(name).unwrap_or_else(|| {
            self.until_restart
                .get(name)
                .map(|change| &change.value)
                .filter(|value| self.accepts(name, value))
                .or_else(|| self.declared_value(name))
        })
    }

    fn is_value(&self, name: &Name, found: Option<&Value>, value: &Value) -> bool {
        match found {
            Some(found) => found == value,
            None => self.default_value(name) == *value,
        }
    }
}

/// Whether the changes take out everything the setting's plugin has.
fn forgets(changes: &Changes, name: &Name) -> bool {
    matches!(name, Name::PluginSetting(id, _)
        if changes.contains_key(&Name::PluginSettings(id.clone())))
}
