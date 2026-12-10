//! The plugin contract documentation under `docs/plugins/` is kept honest by
//! these tests: they fail when a page and the host disagree.
//!
//! The host's side is read from the host itself, not from a second list kept
//! here: the host module's function list is [`HOST_MODULE_DECLARATIONS`], the
//! schema names are the `"proofread.<name>/<n>"` literals of the host's
//! non-test source (this crate's, and that of the crates it delegates answer
//! families to), and the native element names are its `*COMPONENT` constants.
//! The documentation's side is every such name a page mentions.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use proofread_extensions::HOST_MODULE_DECLARATIONS;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn docs() -> Vec<(String, String)> {
    let dir = repository().join("docs/plugins");
    let mut pages: Vec<(String, String)> = fs::read_dir(&dir)
        .expect("docs/plugins exists")
        .map(|entry| entry.expect("a docs entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .map(|path| {
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&path).expect("read a page"),
            )
        })
        .collect();
    pages.sort();
    assert!(!pages.is_empty(), "there are contract pages");
    pages
}

fn all_docs() -> String {
    docs()
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The crates whose source is the host's: this one, and those it delegates the
/// reading of answer families to. A crate that is not there fails the scan
/// rather than leaving its names out.
const HOST_CRATES: &[&str] = &[
    ".",
    "../proofread-forge-protocol",
    "../proofread-forge-transport",
];

/// The host's non-test source: every file of each host crate's `src`, each cut
/// at its unit tests.
fn host_sources() -> Vec<(String, String)> {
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
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("read a source file");
            let code = text
                .split("\n#[cfg(test)]")
                .next()
                .unwrap_or_default()
                .to_owned();
            (path.display().to_string(), code)
        })
        .collect()
}

/// Every `proofread.<name>/<n>` in `text` (letters and hyphens in the name).
fn schema_names(text: &str, quoted: bool) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(found) = text[from..].find("proofread.") {
        let start = from + found;
        from = start + "proofread.".len();
        if quoted && (start == 0 || bytes[start - 1] != b'"') {
            continue;
        }
        let mut at = from;
        while at < bytes.len() && (bytes[at].is_ascii_lowercase() || bytes[at] == b'-') {
            at += 1;
        }
        if at == from || bytes.get(at) != Some(&b'/') {
            continue;
        }
        let name_end = at;
        at += 1;
        let digits = at;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
        }
        if at == digits || (quoted && bytes.get(at) != Some(&b'"')) {
            continue;
        }
        names.insert(format!(
            "proofread.{}/{}",
            &text[from..name_end],
            &text[digits..at]
        ));
    }
    names
}

fn declared_functions() -> BTreeSet<String> {
    HOST_MODULE_DECLARATIONS
        .lines()
        .filter_map(|line| line.trim().strip_prefix("export function "))
        .map(|rest| rest.split('(').next().unwrap().to_owned())
        .collect()
}

fn backticked(text: &str) -> BTreeSet<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_schema_the_host_speaks_is_documented_and_every_documented_schema_exists() {
    let host: BTreeSet<String> = host_sources()
        .iter()
        .flat_map(|(_, code)| schema_names(code, true))
        .collect();
    let documented = schema_names(&all_docs(), false);
    assert!(host.len() >= 18, "the host's schemas were found: {host:?}");
    let undocumented: Vec<_> = host.difference(&documented).collect();
    let unknown: Vec<_> = documented.difference(&host).collect();
    assert!(
        undocumented.is_empty(),
        "the host speaks schemas no page documents: {undocumented:?}"
    );
    assert!(
        unknown.is_empty(),
        "a page names schemas the host does not have: {unknown:?}"
    );
}

#[test]
fn every_host_function_is_documented_and_every_documented_one_exists() {
    let declared = declared_functions();
    assert!(declared.contains("register_forge_provider"), "{declared:?}");

    // The functions the host wires up in code are all in the declaration list.
    let wired: BTreeSet<String> = host_sources()
        .iter()
        .flat_map(|(_, code)| {
            code.lines()
                .filter(|line| line.starts_with("pub const ") && line.contains("FUNCTION: &str"))
                .filter_map(|line| line.split('"').nth(1).map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        wired.is_subset(&declared) && wired.len() + 1 >= declared.len(),
        "the declarations list the functions the host registers: wired {wired:?}, declared {declared:?}"
    );

    let mentioned = backticked(&all_docs());
    for function in &declared {
        assert!(
            mentioned
                .iter()
                .any(|text| text == function || text.starts_with(&format!("{function}("))),
            "no page names the host function `{function}`"
        );
    }
    // Any `register_*` a page names exists.
    let docs = all_docs();
    let mut at = 0;
    while let Some(found) = docs[at..].find("register_") {
        let start = at + found;
        let name: String = docs[start..]
            .chars()
            .take_while(|ch| ch.is_ascii_lowercase() || *ch == '_')
            .collect();
        at = start + name.len();
        assert!(
            declared.contains(&name),
            "a page names `{name}`, which the host does not declare"
        );
    }
}

#[test]
fn every_native_element_is_documented_and_every_documented_one_exists() {
    let host: BTreeSet<String> = host_sources()
        .iter()
        .flat_map(|(_, code)| {
            code.lines()
                .filter(|line| line.starts_with("pub const ") && line.contains("COMPONENT: &str"))
                .filter_map(|line| line.split('"').nth(1).map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(host.len(), 7, "{host:?}");
    let docs = all_docs();
    for element in &host {
        assert!(
            docs.contains(&format!("new {element}(")) || docs.contains(&format!("`{element}`")),
            "no page names the element `{element}`"
        );
    }
}

/// The rows of the README's examples table: package path, contract pages,
/// and what it registers as `(kind, id)`.
type Example = (String, Vec<String>, Vec<(String, String)>);

fn examples() -> Vec<Example> {
    let readme = fs::read_to_string(repository().join("docs/plugins/README.md")).unwrap();
    let mut rows = Vec::new();
    for line in readme.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() != 5
            || !(cells[1].starts_with("`fixtures/") || cells[1].starts_with("`plugins/"))
        {
            continue;
        }
        let package = cells[1].trim_matches('`').to_owned();
        let pages = cells[2]
            .split(',')
            .map(|page| page.trim().to_owned())
            .collect();
        let registers = backticked(cells[3])
            .into_iter()
            .map(|entry| {
                let (kind, id) = entry.split_once(':').expect("kind:id");
                (kind.to_owned(), id.to_owned())
            })
            .collect();
        rows.push((package, pages, registers));
    }
    rows
}

/// The documented examples, for the window-level test that loads them.
#[test]
fn every_example_the_docs_name_exists_and_points_back_at_its_page() {
    let rows = examples();
    assert!(rows.len() >= 8, "the examples table was read: {rows:?}");
    for (package, pages, registers) in &rows {
        let dir = repository().join(package);
        let manifest = fs::read_to_string(dir.join("gpui-shell.json"))
            .unwrap_or_else(|_| panic!("{package} has a manifest"));
        let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
        let entry = manifest["entry"].as_str().expect("an entry");
        let script = fs::read_to_string(dir.join(entry)).expect("the entry script exists");
        let header: String = script
            .lines()
            .take_while(|line| line.starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for page in pages {
            assert!(
                repository().join("docs/plugins").join(page).is_file(),
                "{package}: the page {page} exists"
            );
            assert!(
                header.contains(&format!("docs/plugins/{page}")),
                "{package}: its header comment points at docs/plugins/{page}"
            );
        }
        assert!(!registers.is_empty(), "{package} registers something");
    }
    // Every family has an example, and every family page names one.
    let kinds: BTreeSet<&str> = rows
        .iter()
        .flat_map(|(_, _, registers)| registers.iter().map(|(kind, _)| kind.as_str()))
        .collect();
    for kind in [
        "forge-provider",
        "comparison-tool",
        "grouping-provider",
        "file-filter",
        "finding-action",
        "analyzer",
        "handoff-format",
    ] {
        assert!(kinds.contains(kind), "the table has an example for {kind}");
    }
}

#[test]
fn every_path_and_link_in_the_docs_resolves() {
    let pages = docs();
    let readme = &pages
        .iter()
        .find(|(name, _)| name == "README.md")
        .unwrap()
        .1;
    for (name, text) in &pages {
        // Packages named by path.
        for prefix in ["fixtures/", "plugins/"] {
            let mut at = 0;
            while let Some(found) = text[at..].find(prefix) {
                let start = at + found;
                at = start + prefix.len();
                // `docs/plugins/`, `.../proofread/plugins/` and `$PWD/plugins` are
                // directories, not packages.
                if start > 0 && text.as_bytes()[start - 1] == b'/' {
                    continue;
                }
                let package: String = text[at..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-')
                    .collect();
                if package.is_empty() {
                    continue;
                }
                assert!(
                    repository()
                        .join(prefix)
                        .join(&package)
                        .join("gpui-shell.json")
                        .is_file(),
                    "{name}: `{prefix}{package}` is not a package"
                );
            }
        }
        // Relative links to other pages.
        let mut at = 0;
        while let Some(found) = text[at..].find("](") {
            let start = at + found + 2;
            at = start;
            let target: String = text[start..].chars().take_while(|ch| *ch != ')').collect();
            if target.starts_with("http") {
                continue;
            }
            let file = target.split('#').next().unwrap();
            assert!(
                repository().join("docs/plugins").join(file).is_file(),
                "{name}: the link `{target}` does not resolve"
            );
        }
        // Every page is reachable from the index.
        if name != "README.md" {
            assert!(readme.contains(&format!("]({name}")), "README links {name}");
        }
    }
}

/// The bundled integrations use only what the docs describe: every host
/// function and native element they import is declared by the host and named
/// in the pages.
#[test]
fn the_bundled_plugins_import_only_documented_host_functions_and_elements() {
    let declared = declared_functions();
    let docs = all_docs();
    let elements: BTreeSet<String> = host_sources()
        .iter()
        .flat_map(|(_, code)| {
            code.lines()
                .filter(|line| line.starts_with("pub const ") && line.contains("COMPONENT: &str"))
                .filter_map(|line| line.split('"').nth(1).map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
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
                    assert!(
                        docs.contains(&format!("`{name}"))
                            || docs.contains(&format!("new {name}(")),
                        "{}: `{name}` is not described in the docs",
                        dir.display()
                    );
                }
            }
        }
    }
    assert_eq!(checked, 2, "both bundled plugins were checked");
}
