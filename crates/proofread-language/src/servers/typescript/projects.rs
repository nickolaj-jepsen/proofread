//! Which files to open so that every TypeScript project of a tree is read.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use serde_json::json;

use crate::Language;
use crate::servers::files::{folder_of, is_below};

/// Each project that is open is a program in the server's memory.
const PROJECT_LIMIT: usize = 64;

pub(super) struct Projects {
    pub(super) open: Vec<String>,
    pub(super) left_out: usize,
}

pub(super) fn is_config(name: &str) -> bool {
    matches!(name, "tsconfig.json" | "jsconfig.json")
}

/// One file of each project. The files that belong to none are made into one at
/// the root, where the branch has none there.
pub(super) fn find(tree: &Path, configs: &[String], sources: &[String]) -> Projects {
    let folders: Vec<&str> = configs.iter().map(|path| folder_of(path)).collect();
    let mut best: BTreeMap<Option<&str>, &str> = BTreeMap::new();
    for source in sources {
        let project = folders
            .iter()
            .copied()
            .filter(|folder| is_below(source, folder))
            .max_by_key(|folder| folder.len());
        best.entry(project)
            .and_modify(|best| {
                if rank(source, project) < rank(best, project) {
                    *best = source;
                }
            })
            .or_insert(source);
    }
    if best.contains_key(&None) && !add_root_config(tree, &folders) {
        best.remove(&None);
    }
    let left_out = best.len().saturating_sub(PROJECT_LIMIT);
    Projects {
        open: best
            .into_values()
            .take(PROJECT_LIMIT)
            .map(str::to_owned)
            .collect(),
        left_out,
    }
}

/// Lower for a file that its project more surely includes: many include only
/// their `src`, and leave tests, settings and plain JavaScript out.
fn rank<'a>(path: &'a str, project: Option<&str>) -> (bool, bool, bool, usize, &'a str) {
    let below = project.map_or(path, |project| {
        path[project.len()..].trim_start_matches('/')
    });
    let name = below.rsplit('/').next().unwrap_or(below);
    let is_script = !(name.ends_with(".ts") || name.ends_with(".tsx"));
    let is_aside = [".config.", ".test.", ".spec.", ".d.ts", ".stories."]
        .iter()
        .any(|part| name.contains(part));
    (
        is_script,
        is_aside,
        !below.starts_with("src/"),
        below.matches('/').count(),
        path,
    )
}

fn add_root_config(tree: &Path, projects: &[&str]) -> bool {
    let config = json!({
        "compilerOptions": {
            "allowJs": true,
            "jsx": "preserve",
            "module": "esnext",
            "moduleResolution": "bundler",
            "noEmit": true,
            "skipLibCheck": true,
            "target": "esnext",
        },
        "exclude": projects.iter().copied().chain(["**/node_modules"]).collect::<Vec<_>>(),
    });
    fs::File::create_new(tree.join("jsconfig.json"))
        .and_then(|mut file| file.write_all(config.to_string().as_bytes()))
        .is_ok()
}

pub(super) fn is_source(name: &str) -> bool {
    Language::of_path(name) == Some(Language::TypeScript)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| (*path).to_owned()).collect()
    }

    #[test]
    fn a_file_of_every_project_is_opened() {
        let folder = tempfile::tempdir().unwrap();
        let sources = paths(&[
            "packages/a/vite.config.ts",
            "packages/a/src/deep/one.ts",
            "packages/a/src/main.test.ts",
            "packages/ab/index.js",
            "packages/b/lib/two.tsx",
        ]);
        let configs = paths(&["packages/a/tsconfig.json", "packages/b/tsconfig.json"]);

        let projects = find(folder.path(), &configs, &sources[..3]);
        assert_eq!(projects.open, ["packages/a/src/deep/one.ts"]);
        assert!(!folder.path().join("jsconfig.json").exists());

        let projects = find(folder.path(), &configs, &sources);
        assert_eq!(
            projects.open,
            [
                "packages/ab/index.js",
                "packages/a/src/deep/one.ts",
                "packages/b/lib/two.tsx"
            ]
        );
        let config = fs::read_to_string(folder.path().join("jsconfig.json")).unwrap();
        assert!(config.contains(r#""exclude":["packages/a","packages/b","**/node_modules"]"#));
    }

    #[test]
    fn no_more_projects_are_opened_than_memory_allows() {
        let folder = tempfile::tempdir().unwrap();
        let configs: Vec<_> = (0..70).map(|at| format!("p{at}/tsconfig.json")).collect();
        let sources: Vec<_> = (0..70).map(|at| format!("p{at}/a.ts")).collect();

        let projects = find(folder.path(), &configs, &sources);

        assert_eq!(projects.open.len(), 64);
        assert_eq!(projects.left_out, 6);
    }
}
