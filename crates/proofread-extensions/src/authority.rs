//! The authority a plugin asks for, read from its own inert `capabilities`
//! block before anything runs.
//!
//! gpui-shell 0.11.0 publishes readers for some granted classes but no way to
//! enumerate every requested value (network hosts, for one), so an approval
//! sheet built only from the resolved grant can silently hide authority. This
//! module reads the manifest file itself — the same file the loader reads — and
//! describes every entry it finds. It executes nothing, resolves nothing, and
//! grants nothing: it is presentation for the decision, and the manifest
//! remains the authority that `PluginManager` turns into a policy.
//!
//! Anything this module does not model is printed as compact JSON rather than
//! dropped, and a manifest whose block cannot be read leaves the entry without
//! a description so the host can refuse approval instead of loading blind.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// One manifest's requested authority, as lines the approval sheet shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestedAuthority {
    lines: Vec<String>,
}

impl RequestedAuthority {
    /// The individual requests, in a stable order.
    pub(crate) fn lines(&self) -> &[String] {
        &self.lines
    }

    /// The requests as one line, for the entry's accessible label.
    pub(crate) fn summary(&self) -> String {
        self.lines.join("; ")
    }
}

/// Read every readable manifest under `plugin_dir`, keyed by plugin id.
///
/// This mirrors the discovery layout gpui-shell documents: the directory is one
/// plugin when it holds a manifest, otherwise its subdirectories are. Reading
/// a file is not execution; nothing here touches a script.
pub(crate) fn read_manifests(plugin_dir: &Path) -> BTreeMap<String, RequestedAuthority> {
    let mut authorities = BTreeMap::new();
    for root in manifest_roots(plugin_dir) {
        let Ok(source) = std::fs::read_to_string(root.join("gpui-shell.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<Value>(&source) else {
            continue;
        };
        let Some(id) = manifest.get("id").and_then(Value::as_str) else {
            continue;
        };
        authorities.insert(
            id.to_owned(),
            requested_authority(manifest.get("capabilities")),
        );
    }
    authorities
}

fn manifest_roots(directory: &Path) -> Vec<PathBuf> {
    if directory.join("gpui-shell.json").is_file() {
        return vec![directory.to_path_buf()];
    }
    let mut roots: Vec<PathBuf> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("gpui-shell.json").is_file())
        .collect();
    roots.sort();
    roots
}

/// Describe a `capabilities` value, including the grant that defaults on.
fn requested_authority(capabilities: Option<&Value>) -> RequestedAuthority {
    let mut lines = Vec::new();
    match capabilities {
        None | Some(Value::Null) => lines.push(default_storage()),
        Some(Value::Object(fields)) => {
            let mut names: Vec<&String> = fields.keys().collect();
            names.sort();
            let mut storage_shown = false;
            for name in names {
                let value = &fields[name];
                match name.as_str() {
                    "fs" => describe_fs(value, &mut lines),
                    "network" => describe_network(value, &mut lines),
                    "storage" => {
                        storage_shown = true;
                        describe_storage(value, &mut lines);
                    }
                    "clipboard" => describe_clipboard(value, &mut lines),
                    "process" => describe_process(value, &mut lines),
                    other => lines.push(format!("{other}: {}", compact(value))),
                }
            }
            // An explicit block that omits `storage` still grants it.
            if !storage_shown {
                lines.push(default_storage());
            }
        }
        Some(other) => lines.push(format!("capabilities: {}", compact(other))),
    }
    if lines.is_empty() {
        lines.push("no capabilities requested".to_owned());
    }
    RequestedAuthority { lines }
}

fn default_storage() -> String {
    "storage: its own (granted by default)".to_owned()
}

fn describe_fs(value: &Value, lines: &mut Vec<String>) {
    let Some(fields) = value.as_object() else {
        lines.push(format!("fs: {}", compact(value)));
        return;
    };
    let mut names: Vec<&String> = fields.keys().collect();
    names.sort();
    for name in names {
        let value = &fields[name];
        match name.as_str() {
            "read" => describe_paths("reads files", value, lines),
            "write" => describe_paths("writes files", value, lines),
            "execute" => describe_execute(value, lines),
            other => lines.push(format!("fs.{other}: {}", compact(value))),
        }
    }
}

fn describe_paths(label: &str, value: &Value, lines: &mut Vec<String>) {
    match string_list(value) {
        Some(paths) if paths.is_empty() => {}
        Some(paths) => lines.push(format!("{label}: {}", paths.join(", "))),
        None => lines.push(format!("{label}: {}", compact(value))),
    }
}

fn describe_execute(value: &Value, lines: &mut Vec<String>) {
    match value {
        Value::String(command) if command == "*" => lines.push("runs any command".to_owned()),
        Value::Array(items) if items.iter().all(Value::is_string) && !items.is_empty() => {
            let commands = string_list(value).unwrap_or_default();
            lines.push(format!("runs commands: {}", commands.join(", ")));
        }
        other => lines.push(format!("fs.execute: {}", compact(other))),
    }
}

fn describe_network(value: &Value, lines: &mut Vec<String>) {
    let Some(fields) = value.as_object() else {
        lines.push(format!("network: {}", compact(value)));
        return;
    };
    let mut names: Vec<&String> = fields.keys().collect();
    names.sort();
    for name in names {
        let value = &fields[name];
        match name.as_str() {
            "hosts" => match string_list(value) {
                Some(hosts) if hosts.is_empty() => {}
                Some(hosts) => lines.push(format!("network: {}", hosts.join(", "))),
                None => lines.push(format!("network: {}", compact(value))),
            },
            "http" => match value.as_array() {
                Some(requests) if requests.is_empty() => {}
                Some(requests) => {
                    for request in requests {
                        lines.push(format!("http: {}", describe_http(request)));
                    }
                }
                None => lines.push(format!("network.http: {}", compact(value))),
            },
            other => lines.push(format!("network.{other}: {}", compact(value))),
        }
    }
}

fn describe_http(request: &Value) -> String {
    let Some(fields) = request.as_object() else {
        return compact(request);
    };
    let host = fields.get("host").and_then(Value::as_str);
    let methods = fields
        .get("methods")
        .and_then(string_list)
        .map(|methods| methods.join("|"));
    let (Some(host), Some(methods)) = (host, methods) else {
        return compact(request);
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

fn describe_storage(value: &Value, lines: &mut Vec<String>) {
    match value.as_bool() {
        Some(true) => lines.push("storage: its own".to_owned()),
        Some(false) => lines.push("storage: none".to_owned()),
        None => lines.push(format!("storage: {}", compact(value))),
    }
}

fn describe_clipboard(value: &Value, lines: &mut Vec<String>) {
    let Some(fields) = value.as_object() else {
        lines.push(format!("clipboard: {}", compact(value)));
        return;
    };
    let mut grants = Vec::new();
    if fields.get("read").and_then(Value::as_bool) == Some(true) {
        grants.push("read");
    }
    if fields.get("write").and_then(Value::as_bool) == Some(true) {
        grants.push("write");
    }
    for name in fields.keys() {
        if name != "read" && name != "write" {
            lines.push(format!("clipboard.{name}: {}", compact(&fields[name])));
        }
    }
    lines.push(format!(
        "clipboard: {}",
        if grants.is_empty() {
            "none".to_owned()
        } else {
            grants.join(", ")
        }
    ));
}

fn describe_process(value: &Value, lines: &mut Vec<String>) {
    let Some(fields) = value.as_object() else {
        lines.push(format!("process: {}", compact(value)));
        return;
    };
    if fields.get("exit").and_then(Value::as_bool) == Some(true) {
        lines.push("exit requests".to_owned());
    }
    if let Some(env) = fields.get("env") {
        match string_list(env) {
            Some(names) if names.is_empty() => {}
            Some(names) => lines.push(format!("environment: {}", names.join(", "))),
            None => lines.push(format!("process.env: {}", compact(env))),
        }
    }
    for name in fields.keys() {
        if name != "exit" && name != "env" {
            lines.push(format!("process.{name}: {}", compact(&fields[name])));
        }
    }
}

fn string_list(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?;
    items
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

fn compact(value: &Value) -> String {
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::requested_authority;
    use serde_json::json;

    fn summary(capabilities: serde_json::Value) -> String {
        requested_authority(Some(&capabilities)).summary()
    }

    #[test]
    fn network_hosts_and_scoped_http_requests_are_named() {
        let summary = summary(json!({
            "network": {
                "hosts": ["api.example.com"],
                "http": [{ "host": "api.example.com", "methods": ["GET"], "paths": ["/v1"] }]
            }
        }));
        assert!(summary.contains("network: api.example.com"), "{summary}");
        assert!(
            summary.contains("http: GET https://api.example.com /v1"),
            "{summary}"
        );
    }

    #[test]
    fn an_unmodelled_entry_is_shown_rather_than_dropped() {
        let summary = summary(json!({ "future": { "a": 1 } }));
        assert!(summary.contains(r#"future: {"a":1}"#), "{summary}");
    }

    #[test]
    fn storage_is_listed_even_when_the_block_omits_it() {
        let summary = summary(json!({ "network": { "hosts": ["api.example.com"] } }));
        assert!(
            summary.contains("storage: its own (granted by default)"),
            "{summary}"
        );
    }

    #[test]
    fn unrestricted_command_execution_is_shown() {
        let summary = summary(json!({ "fs": { "execute": "*" } }));
        assert!(summary.contains("runs any command"), "{summary}");
    }

    #[test]
    fn process_environment_and_exit_requests_are_shown() {
        let summary = summary(json!({
            "process": { "exit": true, "env": ["PROOFREAD_FIXTURE_TOKEN"] }
        }));
        assert!(summary.contains("exit requests"), "{summary}");
        assert!(
            summary.contains("environment: PROOFREAD_FIXTURE_TOKEN"),
            "{summary}"
        );
    }
}
