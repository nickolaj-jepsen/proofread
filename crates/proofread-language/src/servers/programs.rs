//! Finding the programs of a server, and trying them.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use super::environment::{Variables, own_folder, writable};
use super::{Tool, Workshop};

pub(crate) fn same_name(name: &OsStr, other: &str) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case(other)
    } else {
        name == other
    }
}

pub(crate) fn variable<'a>(environment: &'a Variables, name: &str) -> Option<&'a OsStr> {
    environment
        .iter()
        .find(|(candidate, value)| same_name(candidate, name) && !value.is_empty())
        .map(|(_, value)| value.as_os_str())
}

/// A folder that a variable names, or one below the home folder.
pub(crate) fn folder(environment: &Variables, name: &str, below_home: &str) -> Option<PathBuf> {
    variable(environment, name)
        .map(PathBuf::from)
        .or_else(|| Some(home(environment)?.join(below_home)))
        .filter(|folder| folder.is_absolute())
}

fn home(environment: &Variables) -> Option<&Path> {
    variable(environment, "HOME")
        .or_else(|| variable(environment, "USERPROFILE"))
        .map(Path::new)
}

/// The programs of this name, in the order of the path. A folder that is not
/// absolute would be looked for in whatever folder a program is started in.
pub(crate) fn on_path(name: &str, environment: &Variables) -> Vec<PathBuf> {
    let endings: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd"]
    } else {
        &[""]
    };
    let Some(path) = variable(environment, "PATH") else {
        return Vec::new();
    };
    std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| {
            endings
                .iter()
                .map(move |ending| folder.join(format!("{name}{ending}")))
        })
        .filter(|program| is_program(program))
        .collect()
}

fn is_program(path: &Path) -> bool {
    let Ok(file) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&file.permissions()) & 0o111 == 0 {
        return false;
    }
    file.is_file()
}

/// What the program chosen for a language is called, without its ending.
pub(crate) fn stem(program: &Path) -> String {
    program
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

/// Runs a program to its end, outside the tree.
pub(crate) fn run(
    workshop: &Workshop<'_>,
    program: &Path,
    arguments: &[OsString],
    environment: &Variables,
    more_readable: &[PathBuf],
) -> Result<std::process::Output, String> {
    let mut readable = needed_by(program, workshop.environment);
    readable.extend_from_slice(more_readable);
    (workshop.run)(Tool {
        program: program.to_owned(),
        arguments: arguments.to_vec(),
        folder: own_folder(workshop),
        environment: environment.clone(),
        readable: existing(readable),
        writable: writable(workshop),
    })
}

/// What it says when it is asked for its version. A stand-in for a program that
/// is not installed, as rustup puts on the path, fails at this.
pub(crate) fn version(
    workshop: &Workshop<'_>,
    program: &Path,
    environment: &Variables,
    more_readable: &[PathBuf],
) -> Option<String> {
    let output = run(
        workshop,
        program,
        &["--version".into()],
        environment,
        more_readable,
    )
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The folders that a program needs to be started: its own, the one that a link
/// leads to, and the packages around a program that Node runs.
pub(crate) fn needed_by(program: &Path, environment: &Variables) -> Vec<PathBuf> {
    let real = program
        .canonicalize()
        .unwrap_or_else(|_| program.to_owned());
    let packages = real
        .ancestors()
        .filter(|folder| folder.ends_with("node_modules"))
        .last();
    let home = home(environment);
    [program.parent(), real.parent(), packages]
        .into_iter()
        .flatten()
        // Everything the reviewer has is below these.
        .filter(|folder| folder.parent().is_some())
        .filter(|folder| home.is_none_or(|home| !home.starts_with(folder)))
        .map(Path::to_owned)
        .chain([program.to_owned(), real.clone()])
        .collect()
}

/// Those that are there, once each.
pub(crate) fn existing(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.retain(|path| path.exists());
    paths.sort();
    paths.dedup();
    paths
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn program(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn programs_are_found_in_the_order_of_the_path() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        program(&at("a/ty"));
        program(&at("b/ty"));
        fs::create_dir_all(at("c/ty")).unwrap();
        fs::create_dir_all(at("d")).unwrap();
        fs::write(at("d/ty"), "not a program").unwrap();
        let path = std::env::join_paths([at("c"), at("b"), "a".into(), at("d"), at("a")]).unwrap();
        let environment = Variables::from([("PATH".into(), path)]);

        assert_eq!(on_path("ty", &environment), [at("b/ty"), at("a/ty")]);
        assert!(on_path("ty", &Variables::new()).is_empty());
    }

    #[test]
    fn a_program_that_node_runs_needs_the_packages_around_it() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let script = root.join("node/lib/node_modules/server/node_modules/x/cli.js");
        program(&script);
        fs::create_dir_all(root.join("node/bin")).unwrap();
        let link = root.join("node/bin/server");
        symlink(&script, &link).unwrap();

        let needed = needed_by(&link, &Variables::new());

        assert!(needed.contains(&root.join("node/lib/node_modules")));
        assert!(needed.contains(&root.join("node/bin")));
        assert!(needed.contains(&script));
    }

    #[test]
    fn a_program_in_the_home_folder_does_not_open_all_of_it() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().canonicalize().unwrap();
        program(&home.join("ty"));
        let environment = Variables::from([("HOME".into(), home.clone().into())]);

        let needed = existing(needed_by(&home.join("ty"), &environment));

        assert_eq!(needed, [home.join("ty")]);
    }
}
