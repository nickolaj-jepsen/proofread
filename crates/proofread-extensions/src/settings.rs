//! The plugin's side of the settings it declares.
//!
//! All plugins share one script context and a later call does not say which of
//! them makes it. So a plugin takes a handle nobody can guess while it loads,
//! and whoever holds it reads that plugin's settings and no other's.

use std::collections::BTreeMap;

use gpui_shell::HostValue;
use proofread_preferences::{PluginSetting, PluginSettings, SettingKind};
use serde_json::Value;

use crate::secrets::Secret;

pub const CLAIM_SETTINGS_FUNCTION: &str = "claim_settings";
pub const READ_SETTING_FUNCTION: &str = "read_setting";

/// The value of each setting that has one, by its key.
pub type SettingValues = BTreeMap<String, Value>;

/// What a plugin that runs can read. The declaration is the one it was loaded
/// with, whatever is in its folder since.
struct Claim {
    declared: PluginSettings,
    values: SettingValues,
    secrets: BTreeMap<String, Secret>,
    handle: Option<String>,
}

impl Claim {
    /// What is chosen for a setting that is no secret, or its default.
    fn value<'a>(&'a self, setting: &'a PluginSetting) -> Option<&'a Value> {
        self.values
            .get(setting.key())
            .filter(|value| setting.accepts(value))
            .or(setting.default_value())
    }
}

#[derive(Default)]
pub(crate) struct SettingsState {
    loading: Option<String>,
    running: BTreeMap<String, Claim>,
}

impl SettingsState {
    pub(crate) fn begin_load(
        &mut self,
        plugin: &str,
        declared: PluginSettings,
        values: SettingValues,
        secrets: BTreeMap<String, Secret>,
    ) {
        self.loading = Some(plugin.to_owned());
        self.running.insert(
            plugin.to_owned(),
            Claim {
                declared,
                values,
                secrets,
                handle: None,
            },
        );
    }

    pub(crate) fn finish_load(&mut self) {
        self.loading = None;
    }

    pub(crate) fn release(&mut self, plugin: &str) {
        self.loading.take_if(|loading| loading == plugin);
        self.running.remove(plugin);
    }

    /// Whether the plugin that loads declares a switch with this key.
    pub(crate) fn loading_declares_switch(&self, key: &str) -> bool {
        let loading = self.loading.as_ref();
        loading
            .and_then(|plugin| self.running.get(plugin)?.declared.setting(key))
            .is_some_and(|setting| *setting.kind() == SettingKind::Switch)
    }

    pub(crate) fn is_on(&self, plugin: &str, key: &str) -> bool {
        self.running
            .get(plugin)
            .and_then(|claim| claim.value(claim.declared.setting(key)?))
            .and_then(Value::as_bool)
            .unwrap_or_default()
    }

    /// Takes up new values and tells whether the plugin would read another. A
    /// setting that its folder no longer declares keeps the value it had.
    pub(crate) fn follow(
        &mut self,
        plugin: &str,
        declared_now: &PluginSettings,
        mut values: SettingValues,
        secrets: BTreeMap<String, Secret>,
    ) -> bool {
        let Some(claim) = self.running.get_mut(plugin) else {
            return false;
        };
        let kept = claim.values.iter().filter(|(key, _)| {
            declared_now.setting(key).is_none() && claim.declared.setting(key).is_some()
        });
        values.extend(kept.map(|(key, value)| (key.clone(), value.clone())));
        let reads = |values: &SettingValues| -> Vec<Option<Value>> {
            let settings = claim.declared.settings().iter();
            settings
                .map(|setting| values.get(setting.key()).cloned())
                .collect()
        };
        let is_changed = reads(&values) != reads(&claim.values) || secrets != claim.secrets;
        claim.values = values;
        claim.secrets = secrets;
        is_changed
    }

    /// Given once for each load: if other code took it first, the plugin is
    /// told instead of sharing it unknowingly.
    fn claim(&mut self) -> Result<String, String> {
        let claim = self
            .loading
            .as_ref()
            .and_then(|plugin| self.running.get_mut(plugin))
            .ok_or_else(|| {
                format!("{CLAIM_SETTINGS_FUNCTION} is only available while a plugin is loading")
            })?;
        if claim.handle.is_some() {
            return Err(format!(
                "{CLAIM_SETTINGS_FUNCTION} was already called while this plugin loaded; call it \
                 once and keep what it returns"
            ));
        }
        let handle = unguessable()?;
        claim.handle = Some(handle.clone());
        Ok(handle)
    }

    fn read(&self, handle: &str, key: &str) -> Result<HostValue, String> {
        let claim = self
            .running
            .values()
            .find(|claim| claim.handle.as_deref() == Some(handle))
            .ok_or("this settings handle belongs to no plugin that is loaded")?;
        let setting = claim.declared.setting(key).ok_or_else(|| {
            format!(
                "the plugin declares no setting \"{key}\" in {}",
                proofread_preferences::PLUGIN_FILE
            )
        })?;
        if *setting.kind() == SettingKind::Secret {
            let secret = claim.secrets.get(key);
            return Ok(secret.map_or(HostValue::Null, |secret| HostValue::from(secret.text())));
        }
        Ok(match claim.value(setting) {
            Some(Value::Bool(is_on)) => HostValue::from(*is_on),
            Some(Value::Number(number)) => number.as_f64().map_or(HostValue::Null, HostValue::from),
            Some(Value::String(text)) => HostValue::from(text.as_str()),
            _ => HostValue::Null,
        })
    }
}

fn unguessable() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| format!("a settings handle could not be made: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(crate) fn claim(
    state: &std::cell::RefCell<SettingsState>,
    _: &gpui_shell::HostArguments,
) -> gpui_shell::HostResult {
    let handle = state.borrow_mut().claim();
    Ok(HostValue::from(handle.map_err(gpui_shell::HostError::new)?))
}

pub(crate) fn read(
    state: &std::cell::RefCell<SettingsState>,
    arguments: &gpui_shell::HostArguments,
) -> gpui_shell::HostResult {
    let (handle, key) = (arguments.string(0)?, arguments.string(1)?);
    let value = state.borrow().read(handle, key);
    value.map_err(gpui_shell::HostError::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn declared(default: i64) -> PluginSettings {
        PluginSettings::parse(
            &json!({"version": 1, "settings": [
                {"key": "rows", "type": "number", "title": "Rows", "min": 0, "max": 9, "step": 1,
                 "default": default},
                {"key": "note", "type": "text", "title": "Note"},
                {"key": "loud", "type": "switch", "title": "Loud", "default": true},
            ]})
            .to_string(),
        )
    }

    fn values(rows: i64) -> SettingValues {
        BTreeMap::from([("rows".to_owned(), json!(rows))])
    }

    fn follow(
        state: &mut SettingsState,
        plugin: &str,
        declared: &PluginSettings,
        values: SettingValues,
    ) -> bool {
        state.follow(plugin, declared, values, BTreeMap::new())
    }

    fn load(state: &mut SettingsState, plugin: &str, rows: i64) -> String {
        state.begin_load(plugin, declared(3), values(rows), BTreeMap::new());
        let handle = state.claim().expect("a handle while it loads");
        state.finish_load();
        handle
    }

    #[test]
    fn a_handle_is_given_once_and_only_while_its_plugin_loads() {
        let mut state = SettingsState::default();
        assert!(
            state
                .claim()
                .unwrap_err()
                .contains("while a plugin is loading")
        );
        state.begin_load("one", declared(3), values(1), BTreeMap::new());
        let handle = state.claim().expect("a handle");
        assert_eq!(handle.len(), 64);
        assert!(state.claim().unwrap_err().contains("already called"));
        state.finish_load();
        assert!(state.claim().is_err());
    }

    #[test]
    fn a_switch_is_followed_for_the_plugin_that_names_it() {
        let mut state = SettingsState::default();
        state.begin_load("one", declared(3), values(1), BTreeMap::new());
        assert!(state.loading_declares_switch("loud"));
        for key in ["rows", "other"] {
            assert!(!state.loading_declares_switch(key), "{key}");
        }
        state.finish_load();
        assert!(!state.loading_declares_switch("loud"));
        assert!(state.is_on("one", "loud") && !state.is_on("two", "loud"));
        let off = BTreeMap::from([("loud".to_owned(), json!(false))]);
        assert!(follow(&mut state, "one", &declared(3), off));
        assert!(!state.is_on("one", "loud") && !state.is_on("one", "rows"));
    }

    #[test]
    fn a_handle_reads_the_settings_of_its_own_plugin() {
        let mut state = SettingsState::default();
        let (one, two) = (load(&mut state, "one", 1), load(&mut state, "two", 2));
        assert_ne!(one, two);
        assert_eq!(state.read(&one, "rows"), Ok(HostValue::from(1.0)));
        assert_eq!(state.read(&two, "rows"), Ok(HostValue::from(2.0)));
        assert_eq!(state.read(&one, "note"), Ok(HostValue::Null));
        let refused = state.read(&one, "other").unwrap_err();
        assert!(
            refused.contains("declares no setting \"other\""),
            "{refused}"
        );
        assert!(state.read("one", "rows").is_err());
        assert!(state.read("", "rows").is_err());
    }

    #[test]
    fn a_secret_is_read_as_text_with_the_handle_of_its_own_plugin() {
        let asks = PluginSettings::parse(
            &json!({"version": 1, "settings": [
                {"key": "api_key", "type": "secret", "title": "API key"},
            ]})
            .to_string(),
        );
        let secrets = |text: &str| {
            let secret = Secret::entered(text).expect("a secret");
            BTreeMap::from([("api_key".to_owned(), secret)])
        };
        let mut state = SettingsState::default();
        state.begin_load(
            "one",
            asks.clone(),
            SettingValues::new(),
            secrets("made-up"),
        );
        let one = state.claim().expect("a handle");
        state.finish_load();
        state.begin_load("two", asks.clone(), SettingValues::new(), BTreeMap::new());
        let two = state.claim().expect("a handle");
        state.finish_load();
        assert_eq!(state.read(&one, "api_key"), Ok(HostValue::from("made-up")));
        assert_eq!(state.read(&two, "api_key"), Ok(HostValue::Null));
        // The preferences are no place for one.
        let in_the_file = BTreeMap::from([("api_key".to_owned(), json!("from the file"))]);
        assert!(state.follow("one", &asks, in_the_file, BTreeMap::new()));
        assert_eq!(state.read(&one, "api_key"), Ok(HostValue::Null));
    }

    #[test]
    fn a_handle_ends_with_its_plugin_and_another_load_gives_another() {
        let mut state = SettingsState::default();
        let old = load(&mut state, "one", 1);
        state.release("one");
        assert!(state.read(&old, "rows").unwrap_err().contains("no plugin"));
        let new = load(&mut state, "one", 1);
        assert!(state.read(&old, "rows").is_err());
        assert!(state.read(&new, "rows").is_ok());
    }

    #[test]
    fn new_values_are_followed_and_only_a_difference_counts() {
        let mut state = SettingsState::default();
        let handle = load(&mut state, "one", 1);
        assert!(!follow(&mut state, "one", &declared(3), values(1)));
        assert!(follow(&mut state, "one", &declared(3), values(4)));
        assert_eq!(state.read(&handle, "rows"), Ok(HostValue::from(4.0)));
        assert!(follow(
            &mut state,
            "one",
            &declared(3),
            SettingValues::new()
        ));
        assert_eq!(state.read(&handle, "rows"), Ok(HostValue::from(3.0)));
        assert!(!follow(&mut state, "two", &declared(3), values(4)));
    }

    #[test]
    fn an_update_in_the_folder_changes_nothing_for_the_code_that_runs() {
        let mut state = SettingsState::default();
        let handle = load(&mut state, "one", 5);
        let none = PluginSettings::default();
        assert!(!follow(&mut state, "one", &none, SettingValues::new()));
        assert_eq!(state.read(&handle, "rows"), Ok(HostValue::from(5.0)));
        let odd = BTreeMap::from([("rows".to_owned(), json!("many"))]);
        assert!(follow(&mut state, "one", &declared(3), odd));
        assert_eq!(state.read(&handle, "rows"), Ok(HostValue::from(3.0)));
    }
}
