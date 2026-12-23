//! What a program is given besides its arguments. In a sandbox it has no
//! network and sees the system's own folders and those it is meant to read, and
//! writes only to those it is meant to write. It can still use up memory and
//! processor time, and it is only as well kept in as the kernel is without
//! faults.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::process::{Halt, run_to_end};

pub(crate) type Environment = BTreeMap<OsString, OsString>;

pub(crate) struct Confined {
    pub(crate) program: PathBuf,
    pub(crate) arguments: Vec<OsString>,
    pub(crate) folder: PathBuf,
    pub(crate) environment: Environment,
    pub(crate) readable: Vec<PathBuf>,
    pub(crate) writable: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub(crate) struct Sandbox {
    bwrap: PathBuf,
}

/// What is seen of the system. Everything else is left out rather than named:
/// people's own files are in more places than can be listed, and so are the
/// sockets of programs that would do things for whoever reaches them, such as
/// the Nix daemon's under `/nix/var` and those under `/run` and `/var`.
const SYSTEM: [&str; 12] = [
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/etc",
    "/opt",
    "/nix/store",
    "/gnu/store",
    "/home/linuxbrew/.linuxbrew",
];

/// NixOS finds its programs through it, and it leads into the store.
const CURRENT_SYSTEM: &str = "/run/current-system";

/// Never shown whole, whoever names them: they hold homes, or sockets.
const TOO_MUCH: [&str; 12] = [
    "/",
    "/home",
    "/root",
    "/run",
    "/run/user",
    "/tmp",
    "/var",
    "/var/lib",
    "/var/run",
    "/nix",
    "/nix/var",
    "/mnt",
];

/// Where systems install `bwrap`. These are looked in first, wherever they are on
/// the `PATH`.
const INSTALLED: [&str; 3] = [
    "/usr/bin",
    "/run/current-system/sw/bin",
    "/run/current-system/profile/bin",
];

impl Sandbox {
    /// The one that was chosen, or else the one that is installed, if it works
    /// here: a container or a hardened kernel may forbid what it needs.
    pub(crate) fn find(environment: &Environment, chosen: Option<&OsStr>) -> Option<Self> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let chosen = chosen.map(PathBuf::from).filter(|it| it.is_absolute());
        let mut folders: Vec<_> = path_entries(environment)
            .filter(|folder| !is_in_a_checkout(folder))
            .collect();
        folders.sort_by_key(|folder| !INSTALLED.iter().any(|it| folder == Path::new(it)));
        let installed = folders
            .into_iter()
            .map(|folder| folder.join("bwrap"))
            .filter(|program| program.is_file());
        chosen
            .into_iter()
            .chain(installed)
            .find_map(|bwrap| Self { bwrap }.if_it_works())
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn program(&self) -> &Path {
        &self.bwrap
    }

    fn if_it_works(self) -> Option<Self> {
        let probe = Confined {
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), "exit 42".into()],
            folder: "/".into(),
            environment: Environment::new(),
            readable: Vec::new(),
            writable: Vec::new(),
        };
        let mut command = self.command(&probe);
        let ended = run_to_end(
            "bwrap",
            &mut command,
            Duration::from_secs(30),
            &Halt::default(),
        );
        ended
            .is_ok_and(|output| output.status.code() == Some(42))
            .then_some(self)
    }

    fn command(&self, confined: &Confined) -> Command {
        let home = confined.environment.get(OsStr::new("HOME")).map(Path::new);
        let mut command = Command::new(&self.bwrap);
        command.args([
            "--unshare-user",
            "--unshare-ipc",
            "--unshare-pid",
            "--unshare-net",
            "--unshare-uts",
            "--unshare-cgroup-try",
            "--die-with-parent",
            "--new-session",
        ]);
        for folder in SYSTEM.map(Path::new) {
            show_system(&mut command, folder);
        }
        command.args(["--proc", "/proc", "--dev", "/dev"]);
        for folder in ["/tmp", "/var/tmp", "/run"] {
            command.args(["--tmpfs", folder]);
        }
        if let Ok(target) = std::fs::read_link(CURRENT_SYSTEM) {
            command.arg("--symlink").arg(target).arg(CURRENT_SYSTEM);
        }
        if let Some(home) = home.filter(|home| home.is_absolute() && *home != Path::new("/")) {
            command.arg("--tmpfs").arg(home);
        }
        for shown in shown(confined, home) {
            command
                .arg(if shown.is_writable {
                    "--bind"
                } else {
                    "--ro-bind"
                })
                .arg(&shown.from)
                .arg(&shown.at);
        }
        command.arg("--chdir").arg(&confined.folder);
        // Not as arguments, which every user of the computer can read.
        command.env_clear().envs(&confined.environment);
        if !confined
            .environment
            .get(OsStr::new("TMPDIR"))
            .is_some_and(|folder| confined.writable.iter().any(|it| it == Path::new(folder)))
        {
            command.env("TMPDIR", "/tmp");
        }
        command
            .arg("--")
            .arg(&confined.program)
            .args(&confined.arguments);
        command
    }
}

/// How the program is started, in the sandbox when there is one.
pub(crate) fn command(sandbox: Option<&Sandbox>, confined: &Confined) -> Result<Command, String> {
    // A name alone would be looked for in places that nobody chose.
    if !confined.program.is_absolute() {
        return Err(format!("{} has no full path.", confined.program.display()));
    }
    if let Some(sandbox) = sandbox {
        return Ok(sandbox.command(confined));
    }
    let mut command = Command::new(&confined.program);
    command
        .args(&confined.arguments)
        .current_dir(&confined.folder)
        .env_clear()
        .envs(&confined.environment);
    Ok(command)
}

/// What a program is told of the environment: nothing that could be a secret,
/// but for what was named for it.
pub(crate) fn environment_for(all: &Environment, named: &Environment) -> Environment {
    let mut given: Environment = all
        .iter()
        .filter(|(name, _)| name.to_str().is_some_and(is_harmless))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    given.extend(
        named
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
    // An entry that is not a full path is one in whatever folder a program
    // happens to be in, and that may be the code under review.
    let name = given.keys().find(|name| is_path(name)).cloned();
    if let Some(name) = name
        && let Ok(path) = std::env::join_paths(path_entries(&given))
    {
        given.insert(name, path);
    }
    given
}

fn is_harmless(name: &str) -> bool {
    const EVERYWHERE: [&str; 5] = ["PATH", "HOME", "LANG", "TERM", "TMPDIR"];
    /// Where NixOS has the libraries of programs that were not built for it.
    const NIX: [&str; 3] = ["NIX_LD", "NIX_LD_LIBRARY_PATH", "LOCALE_ARCHIVE"];
    /// Without these hardly any program starts there.
    const WINDOWS: [&str; 15] = [
        "PATH",
        "PATHEXT",
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "WINDIR",
        "COMSPEC",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMFILES",
        "PROGRAMDATA",
    ];
    EVERYWHERE.contains(&name)
        || NIX.contains(&name)
        || name.starts_with("LC_")
        || cfg!(windows) && WINDOWS.contains(&name.to_ascii_uppercase().as_str())
}

fn is_path(name: &OsStr) -> bool {
    name == "PATH" || cfg!(windows) && name.eq_ignore_ascii_case("PATH")
}

fn path_entries(environment: &Environment) -> impl Iterator<Item = PathBuf> + '_ {
    environment
        .iter()
        .filter(|(name, _)| is_path(name))
        .flat_map(|(_, value)| std::env::split_paths(value))
        .filter(|entry| entry.is_absolute())
}

/// Whether a branch may have brought what is in it: what it has there would be
/// taken for the sandbox. Links are followed first, as a profile of devenv is one
/// to programs that are no part of the project.
fn is_in_a_checkout(folder: &Path) -> bool {
    std::fs::canonicalize(folder)
        .is_ok_and(|folder| folder.ancestors().any(|it| it.join(".git").exists()))
}

fn show_system(command: &mut Command, folder: &Path) {
    match std::fs::symlink_metadata(folder) {
        Ok(found) if found.is_symlink() => {
            if let Ok(target) = std::fs::read_link(folder) {
                command.arg("--symlink").arg(target).arg(folder);
            }
        }
        // It may be closed to this user, and is of no use then.
        Ok(_) => {
            command.arg("--ro-bind-try").arg(folder).arg(folder);
        }
        Err(_) => {}
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Shown {
    from: PathBuf,
    at: PathBuf,
    is_writable: bool,
}

/// What is there beyond the system, a folder before what is in it.
fn shown(confined: &Confined, home: Option<&Path>) -> Vec<Shown> {
    let mut all: BTreeMap<(usize, PathBuf), Shown> = BTreeMap::new();
    // What is inside a folder that is written to is there already. It is never
    // looked up: an earlier program may have put a link in its place that leads
    // to anything of the user's.
    let writable = &confined.writable;
    let inside = |path: &Path, folder: &Path| path != folder && path.starts_with(folder);
    let roots: Vec<PathBuf> = writable
        .iter()
        .filter(|path| !writable.iter().any(|folder| inside(path, folder)))
        .flat_map(|root| [Some(root.clone()), std::fs::canonicalize(root).ok()])
        .flatten()
        .collect();
    let mut show = |path: &Path, is_writable: bool| {
        if roots.iter().any(|root| inside(path, root)) {
            return;
        }
        let Ok(from) = std::fs::canonicalize(path) else {
            return;
        };
        // Programs look a link up and go on with what it leads to.
        for at in [path, from.as_path()] {
            let is_seen = !is_writable && is_of_the_system(at);
            if !at.is_absolute() || is_seen || is_too_much(at, home) || is_too_much(&from, home) {
                continue;
            }
            all.insert(
                (at.components().count(), at.to_owned()),
                Shown {
                    from: from.clone(),
                    at: at.to_owned(),
                    is_writable,
                },
            );
        }
    };
    for entry in path_entries(&confined.environment) {
        show(&entry, false);
    }
    for path in needed_by(&confined.program) {
        show(&path, false);
    }
    show(&confined.folder, false);
    for path in &confined.readable {
        show(path, false);
    }
    for path in &confined.writable {
        show(path, true);
    }
    // What is inside a folder that is shown is seen already, and a path that goes
    // through a link in it is no place that something can be put at.
    let mut shown: Vec<Shown> = Vec::new();
    for next in all.into_values() {
        let around = shown.iter().rfind(|it| next.at.starts_with(&it.at));
        if around
            .is_none_or(|around| next.at == next.from && next.is_writable != around.is_writable)
        {
            shown.push(next);
        }
    }
    shown
}

/// The program, what stands beside it, and for one of npm's the packages it
/// came with.
fn needed_by(program: &Path) -> Vec<PathBuf> {
    let mut needed = vec![program.to_owned()];
    needed.extend(program.parent().map(Path::to_owned));
    if let Ok(real) = std::fs::canonicalize(program) {
        let packages = real
            .ancestors()
            .filter(|folder| folder.file_name() == Some(OsStr::new("node_modules")))
            .last();
        needed.extend(packages.map(Path::to_owned));
        needed.extend(real.parent().map(Path::to_owned));
        needed.push(real);
    }
    needed
}

fn is_of_the_system(path: &Path) -> bool {
    path.starts_with(CURRENT_SYSTEM) || SYSTEM.iter().any(|folder| path.starts_with(folder))
}

fn is_too_much(path: &Path, home: Option<&Path>) -> bool {
    let real = home.and_then(|home| std::fs::canonicalize(home).ok());
    TOO_MUCH.iter().any(|folder| path == Path::new(folder))
        || path.parent() == Some(Path::new("/run/user"))
        || home.is_some_and(|home| home.starts_with(path))
        || real.is_some_and(|home| home.starts_with(path))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn confined(writable: &[&Path]) -> Confined {
        Confined {
            program: "/bin/sh".into(),
            arguments: Vec::new(),
            folder: "/".into(),
            environment: Environment::new(),
            readable: Vec::new(),
            writable: writable.iter().map(|&path| path.to_owned()).collect(),
        }
    }

    #[test]
    fn a_link_left_in_a_folder_that_is_written_to_opens_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let (kept, home) = (folder.join("kept"), folder.join("home"));
        let secret = home.join("secret");
        fs::create_dir_all(&secret).unwrap();
        fs::create_dir(&kept).unwrap();
        let (cache, real) = (kept.join("cache"), kept.join("real"));
        symlink(&secret, &cache).unwrap();
        fs::create_dir(&real).unwrap();
        let only_kept = [Shown {
            from: kept.clone(),
            at: kept.clone(),
            is_writable: true,
        }];

        let mut asked = confined(&[&cache, &real, &kept]);
        assert_eq!(shown(&asked, Some(&home)), only_kept);
        asked.readable = vec![cache.clone()];
        asked.folder = cache;
        assert_eq!(shown(&asked, Some(&home)), only_kept);

        // The folder itself may be reached through a link of the user's.
        let link = folder.join("link");
        symlink(&kept, &link).unwrap();
        let shown = shown(&confined(&[&link.join("cache"), &link]), Some(&home));
        let places: Vec<_> = shown.iter().map(|it| (&it.at, &it.from)).collect();
        assert_eq!(places, [(&kept, &kept), (&link, &kept)]);
    }

    #[test]
    fn a_sandbox_that_a_checkout_brought_is_not_used() {
        let folder = tempfile::tempdir().unwrap();
        let bin = folder.path().join("project/tools/bin");
        fs::create_dir_all(&bin).unwrap();
        // It says what the probe wants to hear, and holds nothing in.
        let started = folder.path().join("started");
        let bwrap = bin.join("bwrap");
        let script = format!("#!/bin/sh\necho x > '{}'\nexit 42\n", started.display());
        fs::write(&bwrap, script).unwrap();
        fs::set_permissions(&bwrap, fs::Permissions::from_mode(0o755)).unwrap();
        let environment = Environment::from([("PATH".into(), bin.into())]);
        fs::create_dir(folder.path().join("project/.git")).unwrap();

        let found = Sandbox::find(&environment, None);

        assert_ne!(found.map(|it| it.bwrap), Some(bwrap));
        assert!(!started.exists());
    }
}
