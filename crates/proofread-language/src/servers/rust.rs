use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use self::project::{Metadata, Packages};
use super::environment::{Variables, guarded, sections, writable};
use super::programs::{existing, folder, needed_by, on_path, run, variable, version};
use super::{Launch, Readiness, Workshop, files, listed};
use crate::{Failure, Language};

mod project;
mod reexports;
mod shared;

/// How many workspaces of one tree are read. Each costs a run of Cargo.
const WORKSPACE_LIMIT: usize = 12;

pub(super) fn prepare(workshop: &Workshop<'_>) -> Result<Launch, Failure> {
    let missing = |sought: &str| Failure::NoServer {
        language: Language::Rust,
        sought: sought.to_owned(),
    };
    let mut environment = guarded(workshop).map_err(Failure::Other)?;
    let rustup = folder(workshop.environment, "RUSTUP_HOME", ".rustup").filter(|it| it.is_dir());
    if let Some(rustup) = &rustup {
        environment.insert("RUSTUP_HOME".into(), rustup.into());
        environment.insert("RUSTUP_AUTO_INSTALL".into(), "0".into());
        if let Some(chosen) = variable(workshop.environment, "RUSTUP_TOOLCHAIN") {
            environment.insert("RUSTUP_TOOLCHAIN".into(), chosen.to_owned());
        }
    }
    let rustup: Vec<PathBuf> = rustup.into_iter().collect();

    let toolchain = Toolchain::find(workshop, &environment, &rustup);
    let candidates = match (workshop.program, &toolchain) {
        (Some(program), _) => vec![program.to_owned()],
        (None, toolchain) => {
            let mut found = on_path("rust-analyzer", workshop.environment);
            found.extend(toolchain.as_ref().and_then(|it| it.own("rust-analyzer")));
            found
        }
    };
    let server = candidates
        .into_iter()
        .find(|program| version(workshop, program, &environment, &rustup).is_some())
        .ok_or_else(|| missing("rust-analyzer"))?;
    let toolchain = toolchain.ok_or_else(|| missing("rustc"))?;
    let cargo = toolchain
        .own("cargo")
        .or_else(|| on_path("cargo", workshop.environment).into_iter().next())
        .ok_or_else(|| missing("cargo"))?;

    environment.insert("RUSTC".into(), toolchain.rustc.clone().into());
    environment.insert("CARGO".into(), cargo.clone().into());
    // The branch may name wrappers in `.cargo/config.toml`; these win over it.
    environment.insert("RUSTC_WRAPPER".into(), "".into());
    environment.insert("RUSTC_WORKSPACE_WRAPPER".into(), "".into());
    environment.insert("CARGO_NET_OFFLINE".into(), "true".into());
    // Or a `rust-toolchain.toml` of the branch chooses which programs run.
    environment.insert("RUSTUP_TOOLCHAIN".into(), toolchain.sysroot.clone().into());
    let cargo_home = folder(workshop.environment, "CARGO_HOME", ".cargo");
    // Not the folder itself: it holds the tokens of registries.
    let downloads: Vec<PathBuf> = cargo_home
        .iter()
        .flat_map(|home| [home.join("registry"), home.join("git")])
        .collect();
    if let Some(home) = &cargo_home {
        environment.insert("CARGO_HOME".into(), home.into());
    }

    let mut toolchain_folders = rustup;
    toolchain_folders.push(toolchain.sysroot.clone());
    let cargo = Cargo {
        workshop,
        program: &cargo,
        environment: &environment,
        host: &toolchain.host,
        readable: [
            vec![workshop.tree.to_owned()],
            downloads.clone(),
            needed_by(&toolchain.rustc, workshop.environment),
            toolchain_folders.clone(),
        ]
        .concat(),
    };
    let sources = cargo_home
        .iter()
        .flat_map(|home| [home.join("registry/src"), home.join("git/checkouts")])
        .collect();
    let mut packages = Packages::new(files::plain(workshop.tree), sources);
    let mut notes = cargo.read_all(&mut packages)?;

    let library_source = library_source(&toolchain.sysroot, workshop.environment, &server);
    if library_source.is_none() {
        notes.push(
            "Names from the standard library are missing: its source is not installed.".to_owned(),
        );
    }
    let project = packages.project(
        &toolchain.cfg,
        Some(&toolchain.sysroot),
        library_source.as_deref(),
    );
    let file = workshop.scratch.join("rust-project.json");
    write_new(&file, &project.file.to_string())
        .map_err(|error| Failure::Other(format!("{} was not written: {error}", file.display())))?;

    let settings = settings(&file);
    let mut readable = needed_by(&server, workshop.environment);
    readable.extend(needed_by(&toolchain.rustc, workshop.environment));
    readable.extend(downloads);
    readable.extend(toolchain_folders);
    readable.extend(library_source.clone());
    let mut outside = project.outside;
    if let Some(source) = library_source {
        // Or it would be `std/std/src/path.rs`.
        outside.push((source.join("std"), "std/".to_owned()));
        outside.push((source, "std/".to_owned()));
    }
    let mut answers = sections(&json!({ "rust-analyzer": settings.clone() }));
    answers.insert(String::new(), settings.clone());
    Ok(Launch {
        program: server,
        arguments: Vec::new(),
        environment,
        initialization: settings,
        settings: answers,
        readiness: Readiness::ServerStatus,
        readable: existing(readable),
        writable: writable(workshop),
        outside,
        open: Vec::new(),
        shared: packages.shared(),
        notes,
    })
}

/// Cargo and the compiler read the branch and may write to the same folder: a
/// link that was left at the name is not written through.
fn write_new(file: &Path, text: &str) -> std::io::Result<()> {
    fs::remove_file(file).ok();
    fs::File::create_new(file)?.write_all(text.as_bytes())
}

/// With build scripts and macros on it would run programs of the branch, and
/// priming its caches reads every dependency whether it is asked about or not.
fn settings(project: &Path) -> Value {
    json!({
        "cargo": { "buildScripts": { "enable": false } },
        "procMacro": { "enable": false },
        "checkOnSave": false,
        "cachePriming": { "enable": false },
        "linkedProjects": [project],
    })
}

/// Why there may be no definition of a name in this file. The server passes over
/// what a `cfg` leaves out on this computer, and does not say so.
pub(super) fn note_of_nothing(text: &str) -> Option<String> {
    ["#[cfg(", "#![cfg("]
        .iter()
        .flat_map(|start| text.split(start).skip(1))
        .any(|condition| !condition.starts_with("test)"))
        .then(|| "Code for another platform or a feature that is off is not read.".to_owned())
}

struct Toolchain {
    rustc: PathBuf,
    sysroot: PathBuf,
    host: String,
    cfg: Vec<String>,
}

impl Toolchain {
    fn find(
        workshop: &Workshop<'_>,
        environment: &Variables,
        readable: &[PathBuf],
    ) -> Option<Self> {
        let ask = |rustc: &Path, arguments: &[&str]| {
            let arguments: Vec<OsString> = arguments.iter().map(Into::into).collect();
            let output = run(workshop, rustc, &arguments, environment, readable).ok()?;
            let text = String::from_utf8(output.stdout).ok()?;
            output.status.success().then_some(text)
        };
        on_path("rustc", workshop.environment)
            .into_iter()
            .find_map(|rustc| {
                let about = ask(&rustc, &["-vV"])?;
                let host = about.lines().find_map(|line| line.strip_prefix("host: "))?;
                let printed = ask(&rustc, &["--print", "sysroot", "--print", "cfg"])?;
                let mut lines = printed.lines();
                let sysroot = PathBuf::from(lines.next()?);
                let own = program_in(&sysroot, "rustc");
                Some(Self {
                    rustc: own.unwrap_or(rustc),
                    host: host.trim().to_owned(),
                    cfg: lines.map(str::to_owned).collect(),
                    sysroot,
                })
            })
    }

    fn own(&self, name: &str) -> Option<PathBuf> {
        program_in(&self.sysroot, name)
    }
}

fn program_in(sysroot: &Path, name: &str) -> Option<PathBuf> {
    let program = sysroot
        .join("bin")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    program.is_file().then_some(program)
}

/// Where the source of the standard library is. Without it a fourth of the
/// names in the tree are not understood either.
fn library_source(sysroot: &Path, environment: &Variables, server: &Path) -> Option<PathBuf> {
    [
        Some(sysroot.join("lib/rustlib/src/rust/library")),
        variable(environment, "RUST_SRC_PATH").map(PathBuf::from),
        named_by_wrapper(server),
    ]
    .into_iter()
    .flatten()
    .find(|source| source.is_absolute() && source.join("core/src/lib.rs").is_file())
}

/// Nixpkgs starts rust-analyzer from a script that names the source, which
/// rust-analyzer does not look at once it is given a project file.
fn named_by_wrapper(server: &Path) -> Option<PathBuf> {
    let script = files::text(server, 16 << 10)?;
    let (_, value) = script.strip_prefix("#!")?.split_once("RUST_SRC_PATH=")?;
    let value = &value[value.find("/nix/store/")?..];
    let end = value.find(|letter: char| "'\"}\n ".contains(letter))?;
    Some(PathBuf::from(&value[..end]))
}

struct Cargo<'a> {
    workshop: &'a Workshop<'a>,
    program: &'a Path,
    environment: &'a Variables,
    host: &'a str,
    readable: Vec<PathBuf>,
}

impl Cargo<'_> {
    /// Reads the workspace at the root, then those that are not part of one that
    /// was read, and says what is missing from them.
    fn read_all(&self, packages: &mut Packages) -> Result<Vec<String>, Failure> {
        let mut read = 0;
        let mut unread = Vec::new();
        let mut incomplete: Vec<(String, &'static str)> = Vec::new();
        for manifest in files::find(self.workshop.tree, |name| name == "Cargo.toml") {
            let path = files::plain(&self.workshop.tree.join(&manifest));
            if packages.has(&path) {
                continue;
            }
            let name = files::folder_of(&manifest).to_owned();
            if read == WORKSPACE_LIMIT {
                unread.push(name);
                continue;
            }
            read += 1;
            match self.metadata(&path) {
                Ok(metadata) => packages.add(metadata),
                Err(complaint) => match self.metadata_alone(&path) {
                    Ok(metadata) => {
                        incomplete.push((name, reason(&complaint)));
                        packages.add(metadata);
                    }
                    Err(_) => unread.push(name),
                },
            }
        }
        if read == 0 {
            return Err(Failure::Other(
                "This revision has no Cargo.toml, so its Rust code cannot be read.".to_owned(),
            ));
        }
        if read == unread.len() {
            return Err(Failure::Other(
                "Cargo could not read the Cargo.toml of this revision.".to_owned(),
            ));
        }
        let mut notes = Vec::new();
        for why in [LOCKFILE, NOT_DOWNLOADED] {
            let names: Vec<String> = incomplete
                .iter()
                .filter(|(_, reason)| *reason == why)
                .map(|(name, _)| name.clone())
                .collect();
            if names.iter().any(String::is_empty) {
                notes.push(format!("Names from dependencies are missing: {why}."));
            } else if !names.is_empty() {
                let names = listed(&names);
                notes.push(format!(
                    "Names from dependencies are missing in {names}: {why}."
                ));
            }
        }
        if !unread.is_empty() {
            notes.push(format!(
                "Cargo packages that could not be read are left out: {}.",
                listed(&unread)
            ));
        }
        Ok(notes)
    }

    fn metadata(&self, manifest: &Path) -> Result<Metadata, String> {
        self.run(manifest, &["--locked", "--filter-platform", self.host])
    }

    fn metadata_alone(&self, manifest: &Path) -> Result<Metadata, String> {
        self.run(manifest, &["--no-deps"])
    }

    /// It is run outside the tree: inside it, Cargo starts the compiler that
    /// the branch names in `.cargo/config.toml`.
    fn run(&self, manifest: &Path, more: &[&str]) -> Result<Metadata, String> {
        let mut arguments: Vec<OsString> = ["metadata", "--format-version", "1", "--offline"]
            .iter()
            .chain(more)
            .map(Into::into)
            .collect();
        arguments.push("--manifest-path".into());
        arguments.push(manifest.into());
        let output = run(
            self.workshop,
            self.program,
            &arguments,
            self.environment,
            &self.readable,
        )?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())
    }
}

const LOCKFILE: &str = "Cargo.lock is not there or is out of date";
const NOT_DOWNLOADED: &str = "they are not downloaded";

fn reason(complaint: &str) -> &'static str {
    if complaint.contains("--locked") || complaint.contains("lock file") {
        LOCKFILE
    } else {
        NOT_DOWNLOADED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_that_may_be_left_out_is_told_from_tests() {
        for (text, is_said) in [
            ("fn a() {}", false),
            ("#[cfg(test)]\nmod tests {}", false),
            (
                "#[cfg(test)]\nmod tests {}\n#[cfg(windows)]\nfn a() {}",
                true,
            ),
            ("#![cfg(feature = \"x\")]", true),
            ("#[cfg(all(test, windows))]", true),
        ] {
            assert_eq!(note_of_nothing(text).is_some(), is_said, "{text}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_name_of_the_project_file_is_not_written_through() {
        let folder = tempfile::tempdir().unwrap();
        let (own, file) = (folder.path().join("own"), folder.path().join("project"));
        fs::write(&own, "mine").unwrap();
        std::os::unix::fs::symlink(&own, &file).unwrap();

        write_new(&file, "{}").unwrap();
        write_new(&file, "{ }").unwrap();

        assert_eq!(fs::read_to_string(&own).unwrap(), "mine");
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ }");
    }
}
