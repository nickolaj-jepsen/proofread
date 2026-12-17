use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use proofread_extensions::HOST_MODULE_DECLARATIONS;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The crates whose source is the host's: this one, and those it delegates the
/// reading of answer families to.
const HOST_CRATES: &[&str] = &[
    ".",
    "../proofread-forge-protocol",
    "../proofread-forge-transport",
];

/// Every file of each host crate's `src`, each cut at its unit tests.
fn host_sources() -> Vec<String> {
    fn walk(dir: &Path, into: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).expect("read src") {
            let path = entry.expect("src entry").path();
            if path.is_dir() {
                walk(&path, into);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                into.push(path);
            }
        }
    }
    let mut files = Vec::new();
    for crate_dir in HOST_CRATES {
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(crate_dir)
                .join("src"),
            &mut files,
        );
    }
    files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("read a source file");
            text.split("\n#[cfg(test)]")
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

/// The string values of the host's `pub const …<suffix>: &str` constants.
fn constants(suffix: &str) -> BTreeSet<String> {
    host_sources()
        .iter()
        .flat_map(|code| {
            code.lines()
                .filter(|line| line.starts_with("pub const ") && line.contains(suffix))
                .filter_map(|line| line.split('"').nth(1).map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn declared_functions() -> BTreeSet<String> {
    HOST_MODULE_DECLARATIONS
        .lines()
        .filter_map(|line| line.trim().strip_prefix("export function "))
        .map(|rest| rest.split('(').next().unwrap().to_owned())
        .collect()
}

#[test]
fn the_declarations_list_the_functions_the_host_registers() {
    let declared = declared_functions();
    assert!(declared.contains("register_forge_provider"), "{declared:?}");
    let wired = constants("FUNCTION: &str");
    assert!(
        wired.is_subset(&declared) && wired.len() + 1 >= declared.len(),
        "wired {wired:?}, declared {declared:?}"
    );
}

#[test]
fn the_bundled_plugins_import_only_declared_host_functions_and_elements() {
    let declared = declared_functions();
    let elements = constants("COMPONENT: &str");
    assert_eq!(elements.len(), 7, "{elements:?}");
    let bundled = repository().join("plugins");
    let mut checked = 0;
    for entry in fs::read_dir(&bundled).expect("plugins directory") {
        let dir = entry.unwrap().path();
        let Ok(script) = fs::read_to_string(dir.join("main.js")) else {
            continue;
        };
        checked += 1;
        for (module, allowed) in [("proofread", &declared), ("proofread-native", &elements)] {
            let marker = format!("from \"{module}\"");
            for line in script
                .lines()
                .filter(|line| line.trim_end_matches(';').ends_with(&marker))
            {
                let names = line
                    .split('{')
                    .nth(1)
                    .and_then(|rest| rest.split('}').next())
                    .unwrap_or_default();
                for name in names
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                {
                    assert!(
                        allowed.contains(name),
                        "{}: imports `{name}` from {module}, which the host does not declare",
                        dir.display()
                    );
                }
            }
        }
    }
    assert_eq!(checked, 2, "both bundled plugins were checked");
}
