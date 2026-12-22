//! The packages of a JavaScript workspace. An installer would link them into
//! `node_modules`; without that an import of one leads nowhere, and its uses in
//! the others are left out without a word.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::servers::files;

const MANIFEST_LIMIT: u64 = 1 << 20;
const PACKAGE_LIMIT: usize = 5_000;

pub(super) struct Linked {
    /// Packages whose entry is a file that only a build makes.
    pub(super) built: Vec<String>,
    /// Those that could not be linked.
    pub(super) unlinked: Vec<String>,
    /// Whether any package depends on others at all.
    pub(super) has_dependencies: bool,
}

struct Manifest {
    folder: String,
    value: Value,
}

/// Links the packages of every workspace of the tree, given its `package.json`
/// and `pnpm-workspace.yaml` files.
pub(super) fn link(tree: &Path, manifests: &[String]) -> Linked {
    let mut packages = Vec::new();
    let mut patterns: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in manifests.iter().take(PACKAGE_LIMIT) {
        let Some(text) = files::text(&tree.join(path), MANIFEST_LIMIT) else {
            continue;
        };
        let folder = files::folder_of(path).to_owned();
        if path.ends_with("pnpm-workspace.yaml") {
            patterns
                .entry(folder)
                .or_default()
                .extend(listed_in_yaml(&text));
        } else if let Ok(value) = serde_json::from_str::<Value>(&text) {
            let own = workspaces(&value);
            if !own.is_empty() {
                patterns.entry(folder.clone()).or_default().extend(own);
            }
            packages.push(Manifest { folder, value });
        }
    }
    let mut linked = Linked {
        built: Vec::new(),
        unlinked: Vec::new(),
        has_dependencies: packages.iter().any(Manifest::has_dependencies),
    };
    for (root, patterns) in &patterns {
        for package in &packages {
            if package.folder == *root || !files::is_below(&package.folder, root) {
                continue;
            }
            let below = package.folder[root.len()..].trim_start_matches('/');
            if !is_member(below, patterns) {
                continue;
            }
            let Some(name) = package.name().filter(|name| is_package_name(name)) else {
                continue;
            };
            if !make_link(&tree.join(root), name, below) {
                linked.unlinked.push(name.to_owned());
            } else if package.needs_a_build(&tree.join(&package.folder)) {
                linked.built.push(name.to_owned());
            }
        }
    }
    linked
}

impl Manifest {
    fn name(&self) -> Option<&str> {
        self.value.get("name")?.as_str()
    }

    fn has_dependencies(&self) -> bool {
        ["dependencies", "devDependencies", "peerDependencies"]
            .iter()
            .filter_map(|kind| self.value.get(kind)?.as_object())
            .any(|dependencies| !dependencies.is_empty())
    }

    /// Whether it names its entry and none of what it names is there.
    fn needs_a_build(&self, folder: &Path) -> bool {
        let mut named = Vec::new();
        for field in ["types", "typings", "module", "main"] {
            named.extend(self.value.get(field).and_then(Value::as_str));
        }
        if let Some(exports) = self.value.get("exports") {
            strings(exports.get(".").unwrap_or(exports), &mut named);
        }
        !named.is_empty()
            && !named.iter().any(|entry| {
                let entry = files::plain(Path::new(&format!("/{entry}")));
                let entry = folder.join(entry.strip_prefix("/").unwrap_or(&entry));
                entry.exists()
                    || ["ts", "js", "d.ts"]
                        .iter()
                        .any(|ending| entry.with_extension(ending).exists())
            })
    }
}

fn strings<'a>(value: &'a Value, into: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => into.push(text),
        Value::Array(values) => values.iter().for_each(|value| strings(value, into)),
        Value::Object(values) => values.values().for_each(|value| strings(value, into)),
        _ => {}
    }
}

fn workspaces(manifest: &Value) -> Vec<String> {
    let listed = match manifest.get("workspaces") {
        Some(Value::Object(object)) => object.get("packages"),
        listed => listed,
    };
    listed
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|pattern| Some(pattern.as_str()?.to_owned()))
        .collect()
}

/// The strings of the `packages` list, in either way that YAML writes a list.
fn listed_in_yaml(text: &str) -> Vec<String> {
    let mut listed = Vec::new();
    let mut lines = text.lines().map(without_comment);
    let Some(first) = lines.find_map(|line| line.strip_prefix("packages:").map(str::trim)) else {
        return listed;
    };
    let clean = |item: &str| item.trim().trim_matches(['"', '\'']).to_owned();
    if let Some(flow) = first.strip_prefix('[') {
        let mut flow = flow.to_owned();
        while !flow.contains(']') {
            let Some(line) = lines.next() else { break };
            flow.push_str(line);
        }
        let end = flow.find(']').unwrap_or(flow.len());
        listed.extend(flow[..end].split(',').map(clean));
    } else {
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            match line.trim_start().strip_prefix("- ") {
                Some(item) => listed.push(clean(item)),
                None => break,
            }
        }
    }
    listed.retain(|item| !item.is_empty());
    listed
}

fn without_comment(line: &str) -> &str {
    if line.trim_start().starts_with('#') {
        return "";
    }
    line.split_once(" #").map_or(line, |(line, _)| line)
}

/// Whether a folder is meant by the patterns, of which a later `!` takes away.
fn is_member(folder: &str, patterns: &[String]) -> bool {
    let path: Vec<&str> = folder.split('/').collect();
    let mut member = false;
    for pattern in patterns {
        let (pattern, wanted) = match pattern.strip_prefix('!') {
            Some(pattern) => (pattern, false),
            None => (pattern.as_str(), true),
        };
        let parts: Vec<&str> = pattern
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        if member != wanted && matches(&path, &parts) {
            member = wanted;
        }
    }
    member
}

/// Follows every way through the pattern at once, so that no pattern takes long.
fn matches(path: &[&str], pattern: &[&str]) -> bool {
    let mut at = vec![false; pattern.len() + 1];
    at[0] = true;
    let past_any = |at: &mut [bool]| {
        for (index, part) in pattern.iter().enumerate() {
            if at[index] && *part == "**" {
                at[index + 1] = true;
            }
        }
    };
    past_any(&mut at);
    for name in path {
        let mut next = vec![false; at.len()];
        for (index, part) in pattern.iter().enumerate() {
            if at[index] {
                if *part == "**" {
                    next[index] = true;
                } else if matches_name(name, part) {
                    next[index + 1] = true;
                }
            }
        }
        past_any(&mut next);
        at = next;
    }
    at[pattern.len()]
}

fn matches_name(name: &str, pattern: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// What npm takes for a name, which as a path leads to one folder below another.
fn is_package_name(name: &str) -> bool {
    let is_part = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['.', '_'])
            && part
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || "-._~".contains(letter))
    };
    let is_whole = match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| is_part(scope) && is_part(name)),
        None => is_part(name),
    };
    is_whole && name.len() <= 214 && name != "node_modules"
}

/// Links `node_modules/<name>` below `root` to one of its folders. What is there
/// already was put there by the branch, or by an earlier server of this copy,
/// and stays.
fn make_link(root: &Path, name: &str, folder: &str) -> bool {
    let modules = root.join("node_modules");
    let mut up = "../".to_owned();
    let mut parent = modules.clone();
    if let Some((scope, _)) = name.split_once('/') {
        parent.push(scope);
        up.push_str("../");
    }
    for folder in [&modules, &parent] {
        if fs::symlink_metadata(folder).is_err() && fs::create_dir(folder).is_err() {
            return false;
        }
        // Below a link of the branch the new one would be made somewhere else.
        if !fs::symlink_metadata(folder).is_ok_and(|folder| folder.is_dir()) {
            return false;
        }
    }
    let link = modules.join(name);
    if fs::symlink_metadata(&link).is_ok() {
        return true;
    }
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(format!("{up}{folder}"), &link);
    #[cfg(windows)]
    let made = {
        let _ = up;
        std::os::windows::fs::symlink_dir(root.join(folder), &link)
    };
    made.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn member(folder: &str, patterns: &[&str]) -> bool {
        let patterns: Vec<String> = patterns.iter().map(|it| (*it).to_owned()).collect();
        is_member(folder, &patterns)
    }

    #[test]
    fn a_pattern_names_folders() {
        assert!(member("packages/a", &["packages/*"]));
        assert!(!member("packages/a/b", &["packages/*"]));
        assert!(member("packages/a/b", &["./packages/**"]));
        assert!(member("a/x/y/test", &["a/**/test"]));
        assert!(member("a/test", &["a/**/test"]));
        assert!(!member("packages/a/test", &["packages/**", "!**/test"]));
        assert!(member("packages/ui-kit", &["packages/ui-*"]));
        assert!(!member("packages/ui", &["packages/ui-*"]));
        assert!(member("tool", &["tool/"]));
        assert!(!member("a", &[]));
    }

    #[test]
    fn a_pattern_made_to_be_slow_is_not() {
        let folder = vec!["a"; 40].join("/");
        let pattern = vec!["**/*a*a*"; 40].join("/") + "/b";
        assert!(!member(&folder, &[&pattern]));
    }

    #[test]
    fn a_list_in_yaml_is_read_in_both_forms() {
        let block = "# packages: no\npackages:\n  # all\n  - 'packages/*'\n\n  - \"apps/**\" # apps\n  - tools\ncatalog:\n  - x\n";
        assert_eq!(listed_in_yaml(block), ["packages/*", "apps/**", "tools"]);
        assert_eq!(listed_in_yaml("packages:\n- a\n- b\n"), ["a", "b"]);
        assert_eq!(
            listed_in_yaml("packages: [\"a\",\n  'b/*', ]\nother: 1"),
            ["a", "b/*"]
        );
        assert!(listed_in_yaml("catalog:\n  a: 1\n").is_empty());
        assert_eq!(listed_in_yaml("packages: [a"), ["a"]);
    }

    #[test]
    fn a_name_that_is_a_path_is_not_a_package() {
        for name in ["a", "@x/a", "lodash.merge", "a_b", "JSONStream"] {
            assert!(is_package_name(name), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            "../a",
            "a/b",
            "/a",
            "@x",
            "@x/",
            "@/a",
            "@x/../a",
            "@../a",
            "@x/a/b",
            "a\\b",
            "a b",
            ".bin",
            "node_modules",
            "a\0",
            "C:",
        ] {
            assert!(!is_package_name(name), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_packages_of_a_workspace_are_linked() {
        let folder = tempfile::tempdir().unwrap();
        let tree = folder.path();
        write(
            tree,
            "package.json",
            r#"{"workspaces":{"packages":["packages/*"]}}"#,
        );
        write(
            tree,
            "packages/a/package.json",
            r#"{"name":"@x/a","exports":{".":{"types":"./dist/a.d.ts"}},"dependencies":{"react":"1"}}"#,
        );
        write(
            tree,
            "packages/b/package.json",
            r#"{"name":"b","main":"./index.ts"}"#,
        );
        write(tree, "packages/b/index.ts", "");
        write(
            tree,
            "packages/evil/package.json",
            r#"{"name":"../../evil"}"#,
        );
        write(tree, "packages/broken/package.json", "{");
        write(tree, "other/package.json", r#"{"name":"other"}"#);
        write(tree, "site/pnpm-workspace.yaml", "packages:\n  - parts/*\n");
        write(tree, "site/parts/c/package.json", r#"{"name":"c"}"#);
        let manifests = files::find(tree, |name| {
            matches!(name, "package.json" | "pnpm-workspace.yaml")
        });

        for _ in 0..2 {
            let linked = link(tree, &manifests);
            assert_eq!(linked.built, ["@x/a"]);
            assert!(linked.unlinked.is_empty());
            assert!(linked.has_dependencies);
        }

        let real = |path: &str| tree.join(path).canonicalize().unwrap();
        assert_eq!(real("node_modules/@x/a"), real("packages/a"));
        assert_eq!(real("node_modules/b"), real("packages/b"));
        assert_eq!(real("site/node_modules/c"), real("site/parts/c"));
        assert_eq!(fs::read_dir(tree.join("node_modules")).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn what_the_branch_put_where_a_link_would_go_is_left_alone() {
        use std::os::unix::fs::symlink;

        let folder = tempfile::tempdir().unwrap();
        let tree = folder.path().join("tree");
        let elsewhere = folder.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        write(&tree, "package.json", r#"{"workspaces":["p/*"]}"#);
        write(&tree, "p/a/package.json", r#"{"name":"@x/a"}"#);
        write(&tree, "p/b/package.json", r#"{"name":"b"}"#);
        write(&tree, "node_modules/b/index.js", "theirs");
        symlink(&elsewhere, tree.join("node_modules/@x")).unwrap();
        let manifests = files::find(&tree, |name| name == "package.json");

        let linked = link(&tree, &manifests);

        assert_eq!(linked.unlinked, ["@x/a"]);
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        assert_eq!(
            fs::read_to_string(tree.join("node_modules/b/index.js")).unwrap(),
            "theirs"
        );
    }
}
