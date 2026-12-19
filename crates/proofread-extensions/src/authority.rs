use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui_shell::plugin::PluginManifest;
use proofread_atomic_file::read_text;
use proofread_preferences::{
    MAX_PLUGIN_FILE, PLUGIN_FILE, PluginSetting, PluginSettings, SettingKind,
};
use serde_json::Value;

pub(crate) const MANIFEST: &str = "gpui-shell.json";

const SECRET: &str = "secret";

const ANY_COMMAND: &str = "fs.execute: *";

/// One thing a plugin asks the runtime for. An approval keeps it as it is
/// written here, so its form must not change; [`Request::words`] may.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Request(String);

impl Request {
    pub(crate) fn new(written: impl Into<String>) -> Self {
        Self(written.into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn is_in(&self, approved: &BTreeSet<Request>) -> bool {
        approved.contains(self)
            || (self.0.starts_with("fs.execute: ")
                && approved.iter().any(|request| request.0 == ANY_COMMAND))
    }

    /// The setting whose secret it asks to read.
    pub(crate) fn secret(&self) -> Option<&str> {
        let (kind, key) = self.0.split_once(": ")?;
        (kind == SECRET).then_some(key)
    }

    /// `declared` is what the plugin says of its settings, and names them.
    pub fn words(&self, declared: &PluginSettings) -> String {
        if let Some(key) = self.secret() {
            let title = declared.setting(key).map_or(key, PluginSetting::title);
            return format!("Read what you enter under “{title}”");
        }
        let (kind, value) = self.0.split_once(": ").unwrap_or((&self.0, ""));
        match kind {
            "storage" if value.is_empty() => "Keep saved data of its own".to_owned(),
            "fs.read" => format!("Read files in {}", place(value)),
            "fs.write" => format!("Write files in {}", place(value)),
            "fs.execute" if value == "*" => "Run any command".to_owned(),
            "fs.execute" => format!("Run {value}"),
            "network" => format!("Connect to {value}"),
            "http" => format!("Send requests: {value}"),
            "clipboard.read" if value.is_empty() => "Read the clipboard".to_owned(),
            "clipboard.write" if value.is_empty() => "Write to the clipboard".to_owned(),
            "process.exit" if value.is_empty() => "Quit Proofread".to_owned(),
            "process.env" => format!("Read the variable {value}"),
            _ => self.0.clone(),
        }
    }
}

fn place(path: &str) -> String {
    for (anchor, words) in [
        ("${pluginDir}", "its own folder"),
        ("${dataDir}", "its data folder"),
    ] {
        match path.strip_prefix(anchor) {
            Some("" | "/") => return words.to_owned(),
            Some(rest) if rest.starts_with('/') => {
                return format!("{words}, under {}", rest.trim_start_matches('/'));
            }
            _ => {}
        }
    }
    match path.strip_prefix("${homeDir}") {
        Some("" | "/") => "your home folder".to_owned(),
        Some(rest) => format!("~{rest}"),
        None => path.to_owned(),
    }
}

/// Everything a plugin asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestedAuthority {
    requests: Vec<Request>,
}

impl RequestedAuthority {
    pub fn requests(&self) -> &[Request] {
        &self.requests
    }

    fn and_secrets(mut self, declared: &PluginSettings) -> Self {
        let settings = declared.settings().iter();
        let secrets = settings.filter(|setting| *setting.kind() == SettingKind::Secret);
        self.requests
            .extend(secrets.map(|setting| Request::new(format!("{SECRET}: {}", setting.key()))));
        self.requests.sort();
        self
    }

    pub(crate) fn beyond(&self, approved: &BTreeSet<Request>) -> Vec<Request> {
        self.requests
            .iter()
            .filter(|request| !request.is_in(approved))
            .cloned()
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FoundFolder {
    pub(crate) root: PathBuf,
    /// From the same reading as `requests`, to tell that what is loaded is what
    /// was listed.
    pub(crate) manifest: PluginManifest,
    pub(crate) requests: RequestedAuthority,
    pub(crate) settings: PluginSettings,
}

/// What can be set for the plugin in a folder: nothing without a file that
/// says so.
fn declared_settings(root: &Path) -> PluginSettings {
    match read_text(&root.join(PLUGIN_FILE), MAX_PLUGIN_FILE) {
        Ok(Some(source)) => PluginSettings::parse(&source),
        Ok(None) => PluginSettings::default(),
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
            let most = MAX_PLUGIN_FILE / 1024;
            PluginSettings::unreadable(&format!("is larger than {most} KB"))
        }
        Err(error) => PluginSettings::unreadable(&format!("cannot be read: {error}")),
    }
}

/// gpui-shell publishes readers for some granted classes but no way to
/// enumerate every requested value (network hosts, for one), so a list built
/// only from the resolved grant can silently hide authority.
///
/// This mirrors the discovery gpui-shell documents, its order included: the
/// first folder with an id has it, and one whose manifest the runtime refuses
/// has none. A directory is one plugin when it holds a manifest, otherwise its
/// subdirectories are.
pub(crate) fn find_folders<'a>(
    directories: impl IntoIterator<Item = &'a Path>,
) -> BTreeMap<String, FoundFolder> {
    let mut found = BTreeMap::new();
    for root in directories.into_iter().flat_map(manifest_roots) {
        let Ok(source) = std::fs::read_to_string(root.join(MANIFEST)) else {
            continue;
        };
        let (Ok(manifest), Ok(fields)) = (
            PluginManifest::parse(&source),
            serde_json::from_str::<Value>(&source),
        ) else {
            continue;
        };
        found.entry(manifest.id().to_owned()).or_insert_with(|| {
            let settings = declared_settings(&root);
            FoundFolder {
                requests: requested_authority(fields.get("capabilities")).and_secrets(&settings),
                settings,
                manifest,
                root,
            }
        });
    }
    found
}

/// The ids the manifests in a directory name, also those of manifests the
/// runtime refuses.
pub(crate) fn claimed_ids(directory: &Path) -> BTreeSet<String> {
    manifest_roots(directory)
        .iter()
        .filter_map(|root| std::fs::read_to_string(root.join(MANIFEST)).ok())
        .filter_map(|source| serde_json::from_str::<Value>(&source).ok())
        .filter_map(|fields| Some(fields.get("id")?.as_str()?.to_owned()))
        .collect()
}

pub(crate) fn manifest_roots(directory: &Path) -> Vec<PathBuf> {
    if directory.join(MANIFEST).is_file() {
        return vec![directory.to_path_buf()];
    }
    let mut roots: Vec<PathBuf> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join(MANIFEST).is_file())
        .collect();
    roots.sort();
    roots
}

#[derive(Default)]
struct Requests(Vec<Request>);

impl Requests {
    fn add(&mut self, kind: &str, value: impl AsRef<str>) {
        let value = value.as_ref();
        self.0.push(Request::new(if value.is_empty() {
            kind.to_owned()
        } else {
            format!("{kind}: {value}")
        }));
    }

    /// A value the runtime does not document is shown as it is written rather
    /// than dropped.
    fn add_raw(&mut self, kind: &str, value: &Value) {
        self.add(kind, value.to_string());
    }

    /// One request for each, so that a new one is told from those approved.
    fn add_each(&mut self, kind: &str, value: &Value) {
        match string_list(value) {
            Some(values) => values.iter().for_each(|value| self.add(kind, value)),
            None => self.add_raw(kind, value),
        }
    }

    fn add_granted(&mut self, kind: &str, value: &Value) {
        match value {
            Value::Bool(true) => self.add(kind, ""),
            Value::Bool(false) => {}
            other => self.add_raw(kind, other),
        }
    }
}

fn requested_authority(capabilities: Option<&Value>) -> RequestedAuthority {
    let mut requests = Requests::default();
    match capabilities {
        None | Some(Value::Null) => requests.add("storage", ""),
        Some(Value::Object(fields)) => {
            for (name, value) in fields {
                match name.as_str() {
                    "fs" => of_each(
                        name,
                        value,
                        &mut requests,
                        |field, value, requests| match field {
                            "read" | "write" => {
                                requests.add_each(&format!("fs.{field}"), value);
                            }
                            "execute" if value == "*" => requests.add("fs.execute", "*"),
                            "execute" => requests.add_each("fs.execute", value),
                            _ => requests.add_raw(&format!("fs.{field}"), value),
                        },
                    ),
                    "network" => {
                        of_each(
                            name,
                            value,
                            &mut requests,
                            |field, value, requests| match field {
                                "hosts" => requests.add_each("network", value),
                                "http" => http(value, requests),
                                _ => requests.add_raw(&format!("network.{field}"), value),
                            },
                        );
                    }
                    "storage" => requests.add_granted("storage", value),
                    "clipboard" => {
                        of_each(name, value, &mut requests, |field, value, requests| {
                            requests.add_granted(&format!("clipboard.{field}"), value);
                        });
                    }
                    "process" => {
                        of_each(name, value, &mut requests, |field, value, requests| {
                            let kind = format!("process.{field}");
                            if field == "env" {
                                requests.add_each(&kind, value);
                            } else {
                                requests.add_granted(&kind, value);
                            }
                        });
                    }
                    other => requests.add_raw(other, value),
                }
            }
            // An explicit block that omits `storage` still grants it.
            if !fields.contains_key("storage") {
                requests.add("storage", "");
            }
        }
        Some(other) => requests.add_raw("capabilities", other),
    }
    let mut requests = requests.0;
    requests.sort();
    requests.dedup();
    RequestedAuthority { requests }
}

fn of_each(
    name: &str,
    value: &Value,
    requests: &mut Requests,
    each: impl Fn(&str, &Value, &mut Requests),
) {
    match value {
        Value::Object(fields) => {
            for (field, value) in fields {
                each(field, value, requests);
            }
        }
        Value::Null => {}
        other => requests.add_raw(name, other),
    }
}

fn http(value: &Value, requests: &mut Requests) {
    match value.as_array() {
        Some(rules) => {
            for rule in rules {
                requests.add("http", describe_http(rule));
            }
        }
        None => requests.add_raw("network.http", value),
    }
}

fn describe_http(request: &Value) -> String {
    let Some(fields) = request.as_object() else {
        return request.to_string();
    };
    let host = fields.get("host").and_then(Value::as_str);
    let methods = fields
        .get("methods")
        .and_then(string_list)
        .map(|methods| methods.join("|"));
    let (Some(host), Some(methods)) = (host, methods) else {
        return request.to_string();
    };
    let scheme = fields
        .get("scheme")
        .and_then(Value::as_str)
        .unwrap_or("https");
    let mut target = format!("{scheme}://{host}");
    if let Some(port) = fields.get("port").and_then(Value::as_u64) {
        target.push_str(&format!(":{port}"));
    }
    let mut scopes = fields
        .get("paths")
        .and_then(string_list)
        .unwrap_or_default();
    scopes.extend(
        fields
            .get("path_prefixes")
            .and_then(string_list)
            .unwrap_or_default()
            .into_iter()
            .map(|prefix| format!("{prefix}*")),
    );
    if scopes.is_empty() {
        format!("{methods} {target}")
    } else {
        format!("{methods} {target} {}", scopes.join(", "))
    }
}

fn string_list(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?;
    items
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn words(capabilities: serde_json::Value) -> Vec<String> {
        requested_authority(Some(&capabilities))
            .requests()
            .iter()
            .map(|request| request.words(&PluginSettings::default()))
            .collect()
    }

    #[test]
    fn network_hosts_and_scoped_http_requests_are_named() {
        let words = words(json!({
            "storage": false,
            "network": {
                "hosts": ["api.example.com", "two.example.com"],
                "http": [{ "host": "api.example.com", "methods": ["GET"], "paths": ["/v1"] }]
            }
        }));
        assert_eq!(
            words,
            [
                "Send requests: GET https://api.example.com /v1",
                "Connect to api.example.com",
                "Connect to two.example.com",
            ]
        );
    }

    #[test]
    fn an_unmodelled_entry_is_shown_rather_than_dropped() {
        let words = words(json!({
            "future": { "a": 1 },
            "clipboard": { "watch": true },
            "fs": { "execute": { "odd": 1 }, "mount": [] },
            "process": "all",
        }));
        assert_eq!(
            words,
            [
                "clipboard.watch",
                r#"Run {"odd":1}"#,
                "fs.mount: []",
                r#"future: {"a":1}"#,
                r#"process: "all""#,
                "Keep saved data of its own",
            ]
        );
    }

    #[test]
    fn storage_is_listed_even_when_the_block_omits_it() {
        assert_eq!(words(json!({})), ["Keep saved data of its own"]);
        assert_eq!(
            requested_authority(None).requests(),
            [Request::new("storage")]
        );
        assert!(words(json!({ "storage": false })).is_empty());
    }

    #[test]
    fn files_commands_variables_and_quitting_are_shown_in_words() {
        let words = words(json!({
            "storage": false,
            "fs": {
                "read": ["${pluginDir}", "${pluginDir}/assets", "${homeDir}/notes", "/srv"],
                "write": ["${dataDir}"],
                "execute": ["git"],
            },
            "clipboard": { "read": true, "write": false },
            "process": { "exit": true, "env": ["PROOFREAD_FIXTURE_TOKEN"] }
        }));
        assert_eq!(
            words,
            [
                "Read the clipboard",
                "Run git",
                "Read files in ~/notes",
                "Read files in its own folder",
                "Read files in its own folder, under assets",
                "Read files in /srv",
                "Write files in its data folder",
                "Read the variable PROOFREAD_FIXTURE_TOKEN",
                "Quit Proofread",
            ]
        );
    }

    #[test]
    fn only_what_was_not_approved_is_beyond_an_approval() {
        let asks = |capabilities: serde_json::Value| requested_authority(Some(&capabilities));
        let one = asks(json!({ "network": { "hosts": ["a"] }, "fs": { "execute": ["git"] } }));
        let approved: BTreeSet<Request> = one.requests().iter().cloned().collect();
        assert!(one.beyond(&approved).is_empty());
        assert!(
            asks(json!({ "network": { "hosts": ["a"] } }))
                .beyond(&approved)
                .is_empty()
        );
        let more = asks(json!({
            "network": { "hosts": ["a", "b"] }, "fs": { "execute": ["git", "sh"] }
        }));
        assert_eq!(
            more.beyond(&approved),
            [Request::new("fs.execute: sh"), Request::new("network: b")]
        );
        let any = BTreeSet::from([Request::new(ANY_COMMAND), Request::new("storage")]);
        assert!(
            asks(json!({ "fs": { "execute": ["sh"] } }))
                .beyond(&any)
                .is_empty()
        );
    }

    fn write_manifest(folder: &Path, host: &str, shell_version: &str) {
        std::fs::create_dir_all(folder).expect("a folder");
        let manifest = json!({
            "id": "same",
            "name": "Same",
            "entry": "main.js",
            "shell-version": shell_version,
            "capabilities": { "network": { "hosts": [host] } }
        });
        std::fs::write(folder.join(MANIFEST), manifest.to_string()).expect("a manifest");
    }

    #[test]
    fn a_folder_the_runtime_refuses_does_not_have_its_id() {
        let place = tempfile::TempDir::new().expect("a temporary directory");
        write_manifest(&place.path().join("a"), "one", "99.0.0");
        write_manifest(&place.path().join("b"), "two", "1.0.0");
        let found = find_folders([place.path()]);
        assert_eq!(found["same"].root, place.path().join("b"));
        assert_eq!(
            found["same"].requests.requests(),
            [Request::new("network: two"), Request::new("storage")]
        );
        assert_eq!(
            claimed_ids(place.path()),
            BTreeSet::from(["same".to_owned()])
        );
    }

    #[test]
    fn a_secret_is_asked_for_by_the_name_the_person_sees() {
        let place = tempfile::TempDir::new().expect("a temporary directory");
        let folder = place.path().join("one");
        write_manifest(&folder, "one", "1.0.0");
        let declared = json!({"version": 1, "settings": [
            {"key": "api_key", "type": "secret", "title": "API key"},
            {"key": "address", "type": "text", "title": "Address"},
        ]});
        std::fs::write(folder.join(PLUGIN_FILE), declared.to_string()).expect("its settings");
        let found = &find_folders([place.path()])["same"];
        let requests = found.requests.requests();
        assert_eq!(
            requests,
            ["network: one", "secret: api_key", "storage"].map(Request::new)
        );
        assert_eq!(
            requests[1].words(&found.settings),
            "Read what you enter under “API key”"
        );
    }

    #[test]
    fn the_first_folder_with_an_id_has_it() {
        let place = tempfile::TempDir::new().expect("a temporary directory");
        for (folder, host) in [("bundled/z", "one"), ("mine/a", "two"), ("mine/b", "three")] {
            write_manifest(&place.path().join(folder), host, "1.0.0");
        }
        let (bundled, mine) = (place.path().join("bundled"), place.path().join("mine"));
        let both = find_folders([bundled.as_path(), mine.as_path()]);
        assert_eq!(both["same"].root, bundled.join("z"));
        let mine = find_folders([mine.as_path()]);
        assert!(mine["same"].root.ends_with("a"));
        let requests = &mine["same"].requests;
        assert!(requests.requests().contains(&Request::new("network: two")));
    }
}
