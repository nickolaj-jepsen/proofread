//! Files that are part of several crates, as the helpers of a package's tests
//! often are. Rust-analyzer takes such a file to be of one of them, and finds
//! no uses in the others.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::servers::files;

const FILE_LIMIT: u64 = 1 << 20;

/// The modules that more than one of these crate roots names.
pub(super) fn modules<'a>(roots: impl Iterator<Item = &'a Path>) -> Vec<PathBuf> {
    let mut named: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for root in roots {
        let Some(folder) = root.parent() else {
            continue;
        };
        let Some(text) = files::text(root, FILE_LIMIT) else {
            continue;
        };
        let mut modules = declared(&text, folder);
        modules.sort();
        modules.dedup();
        for module in modules {
            *named.entry(module).or_default() += 1;
        }
    }
    named.retain(|_, crates| *crates > 1);
    named.into_keys().collect()
}

fn declared(text: &str, folder: &Path) -> Vec<PathBuf> {
    let mut declared = Vec::new();
    let mut path = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("#[path") {
            path = rest.split('"').nth(1);
        } else if let Some(name) = module(line) {
            let candidates = match path.take() {
                Some(path) => vec![folder.join(path)],
                None => vec![
                    folder.join(format!("{name}.rs")),
                    folder.join(name).join("mod.rs"),
                ],
            };
            declared.extend(
                candidates
                    .iter()
                    .map(|path| files::plain(path))
                    .find(|path| path.is_file()),
            );
        } else if !line.is_empty() && !line.starts_with('#') {
            path = None;
        }
    }
    declared
}

fn module(line: &str) -> Option<&str> {
    let line = line.strip_suffix(';')?;
    let (before, name) = line.rsplit_once(' ')?;
    let is_name = name
        .chars()
        .all(|letter| letter.is_alphanumeric() || letter == '_');
    (is_name && (before == "mod" || before.starts_with("pub") && before.ends_with(" mod")))
        .then_some(name)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_module_that_two_crates_name_is_shared() {
        let folder = tempfile::tempdir().unwrap();
        let at = |path: &str| folder.path().join(path);
        for (path, text) in [
            ("one.rs", "mod common;\nmod own;\n"),
            (
                "two.rs",
                "#[allow(dead_code)]\npub(crate) mod common;\nmod other;\n",
            ),
            (
                "more/three.rs",
                "#[path = \"../own.rs\"]\n#[allow(unused)]\nmod named;\nmod common {}\n",
            ),
            ("own.rs", ""),
            ("common/mod.rs", ""),
        ] {
            fs::create_dir_all(at(path).parent().unwrap()).unwrap();
            fs::write(at(path), text).unwrap();
        }
        let roots = [at("one.rs"), at("two.rs"), at("more/three.rs")];

        assert_eq!(
            modules(roots.iter().map(PathBuf::as_path)),
            [at("common/mod.rs"), at("own.rs")]
        );
    }
}
