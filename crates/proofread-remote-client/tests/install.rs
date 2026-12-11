//! Installing the helper on a host: through the loopback ssh stand-in with a
//! throwaway home, under bash, sh and fish as the login shell; and over real
//! ssh to `PROOFREAD_TEST_SSH_HOST`.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use proofread_git::RepositoryOpen;
use proofread_remote_client::{Alias, RemoteHosts, SshConnector};
use tempfile::TempDir;

/// The login shells every install command must read the same under.
const SHELLS: [&str; 3] = ["bash", "sh", "fish"];

/// A repository with `subjects` committed in order, oldest first, at `path`.
fn repository(path: &Path, subjects: &[&str]) {
    let repository = git2::Repository::init(path).expect("a new repository");
    let author = git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1_700_000_000, 0))
        .expect("a signature");
    let tree = {
        let mut index = repository.index().expect("the index");
        let id = index.write_tree().expect("an empty tree");
        repository.find_tree(id).expect("the tree")
    };
    let mut parent = None;
    for subject in subjects {
        let parents: Vec<_> = parent.iter().collect();
        let id = repository
            .commit(Some("HEAD"), &author, &author, subject, &tree, &parents)
            .expect("commit");
        parent = Some(repository.find_commit(id).expect("the commit"));
    }
}

/// The helper binary this checkout builds, built now so it is current.
fn built_helper() -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = std::process::Command::new(cargo)
        .args([
            "build",
            "--locked",
            "-p",
            "proofread-remote",
            "--bin",
            "proofread-remote",
        ])
        .arg("--message-format=json")
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("cargo runs");
    assert!(output.status.success(), "the helper builds");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|message| {
            let executable = message.get("executable")?.as_str()?;
            executable
                .ends_with("/proofread-remote")
                .then(|| PathBuf::from(executable))
        })
        .expect("cargo names the helper it built")
}

/// The helper, built once for every test in this binary.
fn helper() -> &'static Path {
    static HELPER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HELPER.get_or_init(built_helper)
}

/// `program` on this `PATH`.
fn on_path(program: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            panic!("`{program}` is needed on PATH as a login shell (the dev shell has it)")
        })
}

/// A host played by the loopback stand-in: its own home, `shell` as its
/// login shell, and [`Host::bin`] ahead of its `PATH` for programs a test
/// replaces.
struct Host {
    dir: TempDir,
}

impl Host {
    fn new(shell: &'static str) -> Self {
        let dir = tempfile::tempdir().expect("a temporary folder");
        for folder in ["home", "work"] {
            std::fs::create_dir(dir.path().join(folder)).expect("a folder");
        }
        let host = Self { dir };
        std::fs::create_dir_all(host.bin()).expect("a folder");
        let loopback = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-loopback.sh");
        let path = std::env::var("PATH").unwrap_or_default();
        host.script(
            "ssh",
            &format!(
                "#!/bin/sh\nif [ -f '{}' ]; then cat '{}'; fi\nexec env HOME='{}' SHELL='{}' PATH='{}:{path}' '{}' \"$@\"\n",
                host.banner().display(),
                host.banner().display(),
                host.home().display(),
                on_path(shell).display(),
                host.bin().display(),
                loopback.display(),
            ),
        );
        host
    }

    /// Where a program the host's shell finds first goes. NixOS's fish sets
    /// its own `PATH` at start, keeping only the home's `.nix-profile/bin`
    /// ahead of the system's, so the folder is that one under every shell.
    fn bin(&self) -> PathBuf {
        self.home().join(".nix-profile/bin")
    }

    /// Write an executable script `name`: the stand-in `ssh` itself, or, in
    /// [`Self::bin`], a program the host's shell finds first.
    fn script(&self, name: &str, text: &str) {
        let path = if name == "ssh" {
            self.dir.path().join(name)
        } else {
            self.bin().join(name)
        };
        std::fs::write(&path, text).expect("write a script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("make it executable");
    }

    /// What the host's shell startup files print on stdout before any
    /// command's own output, when the file exists.
    fn banner(&self) -> PathBuf {
        self.dir.path().join("banner")
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// The folder the helper is installed in.
    fn installed(&self) -> PathBuf {
        self.home().join(".cache/proofread/remote")
    }

    /// The names in the install folder, sorted.
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.installed())
            .map(|entries| {
                entries
                    .map(|entry| entry.expect("an entry").file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The app's way to this host, as a fresh app would make it.
    fn hosts(&self) -> RemoteHosts {
        let ssh = self.dir.path().join("ssh");
        RemoteHosts::new(Arc::new(SshConnector::new(ssh, helper().to_owned())))
    }

    /// A repository in the host's work folder.
    fn repository(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join("work").join(name);
        repository(&path, &["Installed, first", "Installed, second"]);
        path
    }
}

fn alias() -> Alias {
    Alias::new("test").expect("an alias")
}

/// Open `path` through `hosts` and read its newest commit's subject.
fn newest(hosts: &RemoteHosts, path: &Path, shell: &str) -> String {
    let opened = hosts.open(&alias(), path);
    assert!(
        matches!(opened, RepositoryOpen::Ready(_)),
        "under {shell}: {opened:?}"
    );
    let page = hosts
        .read_history_at(&alias(), path, None, None, 1)
        .unwrap_or_else(|problem| panic!("under {shell}: {problem}"));
    page.entries()[0].subject().to_owned()
}

/// The file name of the helper this checkout builds, once installed.
fn helper_name() -> String {
    let file = std::fs::File::open(helper()).expect("the helper");
    let build = proofread_remote_protocol::build_id(file).expect("its build id");
    format!("proofread-remote-{build}")
}

#[test]
fn install_the_first_connect_leaves_one_helper_and_the_second_writes_nothing() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
        assert_eq!(host.files(), [helper_name()], "under {shell}");
        let installed = host.installed().join(helper_name());
        let first = std::fs::metadata(&installed).expect("the helper");
        assert_eq!(
            first.len(),
            std::fs::metadata(helper()).expect("the built helper").len(),
            "under {shell}: the whole helper was written"
        );
        // A new app connects again: the helper is run, not written again.
        assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
        let second = std::fs::metadata(&installed).expect("the helper");
        assert_eq!(
            (first.ino(), first.mtime(), first.mtime_nsec()),
            (second.ino(), second.mtime(), second.mtime_nsec()),
            "under {shell}: the second connect wrote nothing"
        );
        assert_eq!(host.files(), [helper_name()], "under {shell}");
    }
}

#[test]
fn install_removes_an_old_helper_and_keeps_a_stray_file() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        std::fs::create_dir_all(host.installed()).expect("the install folder");
        std::fs::write(
            host.installed().join("proofread-remote-0.0.1-00000000"),
            "old",
        )
        .expect("an old helper");
        std::fs::write(host.installed().join("notes.txt"), "mine").expect("a stray file");
        std::fs::write(host.home().join(".cache/proofread/cargo"), "the app's own")
            .expect("another entry of the cache");
        assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
        let mut expected = vec!["notes.txt".to_owned(), helper_name()];
        expected.sort();
        assert_eq!(host.files(), expected, "under {shell}");
        assert_eq!(
            std::fs::read_to_string(host.home().join(".cache/proofread/cargo")).ok(),
            Some("the app's own".to_owned()),
            "under {shell}: nothing outside the install folder is touched"
        );
    }
}

#[test]
fn install_by_two_connects_at_once_never_leaves_a_partial_file() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        std::thread::scope(|scope| {
            let connects: Vec<_> = (0..2)
                .map(|_| scope.spawn(|| newest(&host.hosts(), &path, shell)))
                .collect();
            for connect in connects {
                assert_eq!(connect.join().expect("a connect"), "Installed, second");
            }
        });
        assert_eq!(host.files(), [helper_name()], "under {shell}");
        assert_eq!(
            std::fs::read(host.installed().join(helper_name())).expect("the helper"),
            std::fs::read(helper()).expect("the built helper"),
            "under {shell}"
        );
    }
}

#[test]
fn install_refuses_an_alias_that_ssh_would_read_as_an_option() {
    let host = Host::new("sh");
    let marker = host.dir.path().join("x");
    let alias = format!("-oProxyCommand=touch {}", marker.display());
    assert!(Alias::new(&alias).is_err(), "{alias} is refused");
    assert!(!marker.exists());
    assert!(host.files().is_empty(), "nothing was installed");
}

#[test]
fn install_opens_a_path_a_shell_would_read_and_runs_none_of_it() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let name = "a;b $(touch x) c'd\\e";
        let path = host.repository(name);
        let hosts = host.hosts();
        assert_eq!(newest(&hosts, &path, shell), "Installed, second");
        for dir in [host.dir.path(), &host.home(), &host.dir.path().join("work")] {
            assert!(!dir.join("x").exists(), "under {shell}: no x in {dir:?}");
        }
        assert!(
            std::env::current_dir()
                .map(|dir| !dir.join("x").exists())
                .unwrap_or(true)
        );
    }
}

#[test]
fn install_says_proofread_cannot_run_on_another_system() {
    for shell in SHELLS {
        let host = Host::new(shell);
        host.script("uname", "#!/bin/sh\necho Darwin arm64\n");
        let opened = host.hosts().open(&alias(), Path::new("/srv/repo"));
        let RepositoryOpen::Unusable { problem, .. } = opened else {
            panic!("under {shell}: {opened:?}");
        };
        assert_eq!(
            problem, "Proofread can't run on test yet (Darwin arm64).",
            "under {shell}"
        );
        assert!(
            host.files().is_empty(),
            "under {shell}: nothing was installed"
        );
    }
}

#[test]
fn install_tolerates_a_banner_before_the_helper_and_before_the_install_marker() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        std::fs::write(
            host.banner(),
            "Welcome to the host\nLast login: never\n\nmotd line\n",
        )
        .expect("a banner");
        // The first connect finds no helper, so the banner comes before the
        // install marker; the second, before the hello.
        for _ in 0..2 {
            assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
            assert_eq!(host.files(), [helper_name()], "under {shell}");
        }
    }
}

#[test]
fn install_gives_up_on_a_banner_that_never_ends() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        std::fs::write(host.banner(), "noise noise noise\n".repeat(300)).expect("a banner");
        let opened = host.hosts().open(&alias(), &path);
        let RepositoryOpen::Unusable { problem, .. } = opened else {
            panic!("under {shell}: {opened:?}");
        };
        assert!(
            problem.contains("printed too much before the helper started"),
            "under {shell}: {problem}"
        );
        assert!(
            host.files().is_empty(),
            "under {shell}: nothing was installed"
        );
    }
}

#[test]
fn install_of_a_short_upload_leaves_no_helper_and_no_temporary_file() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        // The upload's `cat` reads only part of the helper.
        host.script("cat", "#!/bin/sh\nexec head -c 1000\n");
        let opened = host.hosts().open(&alias(), &path);
        let RepositoryOpen::Unusable { problem, .. } = opened else {
            panic!("under {shell}: {opened:?}");
        };
        assert!(
            problem.contains("could not be installed"),
            "under {shell}: {problem}"
        );
        assert!(host.files().is_empty(), "under {shell}: {:?}", host.files());
    }
}

/// Set the modification time of `path` to `age` ago.
fn age(path: &Path, age: std::time::Duration) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("the file")
        .set_modified(std::time::SystemTime::now() - age)
        .expect("set the time");
}

#[test]
fn install_prunes_an_old_temporary_upload_and_keeps_a_fresh_one() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        std::fs::create_dir_all(host.installed()).expect("the install folder");
        let old = host.installed().join(".proofread-remote-0.0.1-aa.111");
        let fresh = host.installed().join(".proofread-remote-0.0.1-bb.222");
        for file in [&old, &fresh] {
            std::fs::write(file, "partial").expect("a temporary upload");
        }
        age(&old, std::time::Duration::from_secs(3 * 24 * 60 * 60));
        assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
        let mut expected = vec![".proofread-remote-0.0.1-bb.222".to_owned(), helper_name()];
        expected.sort();
        assert_eq!(host.files(), expected, "under {shell}");
    }
}

#[test]
fn install_keeps_an_old_dotfile_in_a_folder_inside_the_install_folder() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        let nested = host.installed().join("keep");
        std::fs::create_dir_all(&nested).expect("a nested folder");
        let inner = nested.join(".proofread-remote-0.0.1-aa.111");
        std::fs::write(&inner, "not ours").expect("a file");
        age(&inner, std::time::Duration::from_secs(3 * 24 * 60 * 60));
        assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
        assert!(inner.exists(), "under {shell}");
    }
}

#[test]
fn install_replaces_an_installed_helper_that_is_not_the_build_its_name_says() {
    for shell in SHELLS {
        let host = Host::new(shell);
        let path = host.repository("repo");
        assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
        let installed = host.installed().join(helper_name());
        // Still a working helper, but not the file its name says.
        let mut corrupted = std::fs::OpenOptions::new()
            .append(true)
            .open(&installed)
            .expect("the installed helper");
        std::io::Write::write_all(&mut corrupted, b"corrupted").expect("append");
        drop(corrupted);
        assert_eq!(newest(&host.hosts(), &path, shell), "Installed, second");
        assert_eq!(host.files(), [helper_name()], "under {shell}");
        assert_eq!(
            std::fs::read(&installed).expect("the helper"),
            std::fs::read(helper()).expect("the built helper"),
            "under {shell}: the helper is the built one again"
        );
    }
}

/// Over the system's `ssh` to `PROOFREAD_TEST_SSH_HOST` (only ever
/// `localhost`): the helper is installed into `~/.cache/proofread/remote/`,
/// found there by a second connect, and the folder is removed afterwards.
#[test]
fn install_over_real_ssh_writes_one_helper_then_cleans_it_away() {
    let Some(host) = std::env::var("PROOFREAD_TEST_SSH_HOST")
        .ok()
        .filter(|host| !host.is_empty())
    else {
        eprintln!("skipped: set PROOFREAD_TEST_SSH_HOST=localhost to run over real ssh");
        return;
    };
    let home = std::env::var_os("HOME").expect("a home");
    let installed = Path::new(&home).join(".cache/proofread/remote");
    let dir = tempfile::tempdir().expect("a temporary folder");
    let path = dir.path().join("repo");
    repository(&path, &["Over ssh, first", "Over ssh, second"]);
    let alias = Alias::new(&host).expect("an alias");
    let read = |hosts: &RemoteHosts| {
        let opened = hosts.open(&alias, &path);
        assert!(matches!(opened, RepositoryOpen::Ready(_)), "{opened:?}");
        hosts
            .read_history_at(&alias, &path, None, None, 1)
            .expect("a history page")
            .entries()[0]
            .subject()
            .to_owned()
    };
    let connect = || RemoteHosts::new(Arc::new(SshConnector::new("ssh", helper().to_owned())));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_eq!(read(&connect()), "Over ssh, second");
        let mut names: Vec<_> = std::fs::read_dir(&installed)
            .expect("the install folder")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        names.sort();
        println!("installed over ssh {host}: {names:?}");
        assert!(names.iter().any(|name| *name == *helper_name()));
        let first = std::fs::metadata(installed.join(helper_name())).expect("the helper");
        assert_eq!(read(&connect()), "Over ssh, second");
        let second = std::fs::metadata(installed.join(helper_name())).expect("the helper");
        assert_eq!(
            first.ino(),
            second.ino(),
            "the second connect wrote nothing"
        );
    }));
    // U12: the folder is this machine's real cache; only `remote/` is removed.
    std::fs::remove_dir_all(&installed).ok();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}
