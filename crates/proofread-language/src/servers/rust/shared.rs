//! Files that are part of several crates, as the helpers of a package's tests
//! often are. Rust-analyzer takes such a file to be of one of them, and finds
//! no uses in the others.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::servers::files;

const FILE_LIMIT: u64 = 1 << 20;
/// Files looked at for all the crates of a package together.
const MOST_STEPS: usize = 100_000;

/// A file, and the folder of the modules that it names.
type Module = (PathBuf, PathBuf);

/// The files of the tree that are part of more than one of the crates with these
/// roots.
pub(super) fn files_of_several<'a>(
    tree: &Path,
    roots: impl ExactSizeIterator<Item = &'a Path>,
) -> Vec<PathBuf> {
    if roots.len() < 2 {
        return Vec::new();
    }
    let mut crates: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut declared_by: HashMap<Module, Vec<Module>> = HashMap::new();
    let mut steps = 0;
    for root in roots {
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut open = vec![beside(root.to_owned())];
        while let Some(module) = open.pop() {
            steps += 1;
            if steps > MOST_STEPS {
                break;
            }
            if !seen.insert(module.0.clone()) {
                continue;
            }
            let declared = declared_by
                .entry(module)
                .or_insert_with_key(|(file, folder)| {
                    files::text(file, FILE_LIMIT)
                        .map(|text| declared(&text, file, folder))
                        .unwrap_or_default()
                });
            open.extend(
                // The branch may name any file of the computer.
                declared
                    .iter()
                    .filter(|(file, _)| file.starts_with(tree))
                    .cloned(),
            );
        }
        for file in seen {
            *crates.entry(file).or_default() += 1;
        }
    }
    crates.retain(|_, crates| *crates > 1);
    crates.into_keys().collect()
}

/// A file whose modules are next to it.
fn beside(file: PathBuf) -> Module {
    let folder = file.parent().map(Path::to_owned).unwrap_or_default();
    (file, folder)
}

fn declared(text: &str, file: &Path, folder: &Path) -> Vec<Module> {
    let mut declared = Vec::new();
    let mut path = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("#[path") {
            path = rest.split('"').nth(1);
        } else if let Some(name) = module(line) {
            let candidates = match path.take() {
                // From the file, wherever its modules are.
                Some(path) => vec![beside(files::plain(&file.with_file_name(path)))],
                None => vec![
                    (folder.join(format!("{name}.rs")), folder.join(name)),
                    beside(folder.join(name).join("mod.rs")),
                ],
            };
            declared.extend(candidates.into_iter().find(|(file, _)| file.is_file()));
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
    fn what_two_crates_name_is_shared_with_all_it_names() {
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
            ("own.rs", "#[path = \"/etc/passwd\"]\nmod passwd;\n"),
            ("common/mod.rs", "mod deep;\n"),
            ("common/deep.rs", "mod deeper;\nmod lost;\n"),
            (
                "common/deep/deeper.rs",
                "#[path = \"../side.rs\"]\nmod side;\n",
            ),
            ("common/side.rs", "mod beside;\n"),
            ("common/beside.rs", "#[path = \"mod.rs\"]\nmod around;\n"),
            ("other.rs", ""),
        ] {
            fs::create_dir_all(at(path).parent().unwrap()).unwrap();
            fs::write(at(path), text).unwrap();
        }
        let roots = [at("one.rs"), at("two.rs"), at("more/three.rs")];

        assert_eq!(
            files_of_several(folder.path(), roots.iter().map(PathBuf::as_path)),
            [
                "common/beside.rs",
                "common/deep/deeper.rs",
                "common/deep.rs",
                "common/mod.rs",
                "common/side.rs",
                "own.rs"
            ]
            .map(at)
        );
        assert!(
            files_of_several(folder.path(), [at("one.rs")].iter().map(PathBuf::as_path)).is_empty()
        );
    }
}
