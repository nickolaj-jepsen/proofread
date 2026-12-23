//! The environment of a project, and the little of it that a server is given.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use super::Workshop;
use super::programs;
use crate::Isolation;
use crate::process::{Halt, run_to_end};

pub(crate) type Variables = BTreeMap<OsString, OsString>;

const PATIENCE: Duration = Duration::from_secs(60);
/// A flake that changes is only seen after this long.
const KEPT_FOR: Duration = Duration::from_secs(600);
const KEPT_PROJECTS: usize = 16;

struct Kept {
    checkout: PathBuf,
    changed: Option<SystemTime>,
    base: Variables,
    at: Instant,
    environment: Variables,
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// The environment a shell would have in `checkout`, and what is wrong with it.
///
/// This runs the `.envrc` of the reviewer's own checkout, outside the sandbox.
/// Direnv refuses one that the reviewer has not allowed or that changed since,
/// but not one whose other files changed: with `use flake` it runs what the
/// `flake.nix` that is checked out says. That may be the branch under review, so
/// where a sandbox is required direnv is not started, nor is what it said for
/// another question used.
pub(super) fn project_environment(
    checkout: &Path,
    base: &Variables,
    isolation: Isolation,
    halt: &Halt,
) -> (Variables, Option<String>) {
    // Before it is searched for direnv, and again after direnv added to it.
    let base = without_programs_in(checkout, base.clone());
    let Some(file) = direnv_file(checkout) else {
        return (base, None);
    };
    if isolation == Isolation::Required {
        return (base, Some(NOT_USED.to_owned()));
    }
    let (environment, note) = with_direnv(checkout, &file, &base, halt);
    (without_programs_in(checkout, environment), note)
}

const NOT_USED: &str = "The project's direnv environment is not used for a pull request: install \
     it outside the project, or choose a program in Settings.";

fn direnv_file(checkout: &Path) -> Option<PathBuf> {
    checkout
        .ancestors()
        .map(|folder| folder.join(".envrc"))
        .find(|file| file.is_file())
}

fn with_direnv(
    checkout: &Path,
    file: &Path,
    base: &Variables,
    halt: &Halt,
) -> (Variables, Option<String>) {
    let direnv = programs::on_path("direnv", base).into_iter().next();
    let Some(direnv) = direnv else {
        return (base.clone(), None);
    };
    let changed = file.metadata().and_then(|file| file.modified()).ok();
    if let Some(environment) = remembered(checkout, changed, base) {
        return (environment, None);
    }
    match export(&direnv, checkout, base, PATIENCE, halt) {
        Ok(environment) => {
            remember(Kept {
                checkout: checkout.to_owned(),
                changed,
                base: base.clone(),
                at: Instant::now(),
                environment: environment.clone(),
            });
            (environment, None)
        }
        Err(refusal) => {
            let folder = file.parent().unwrap_or(checkout).display();
            let why = match refusal {
                Refusal::NotAllowed => format!("direnv has not been allowed in {folder}."),
                Refusal::Failed(why) => why,
            };
            let note = format!("{why} The project's own tools are not used.");
            (base.clone(), Some(note))
        }
    }
}

fn remembered(checkout: &Path, changed: Option<SystemTime>, base: &Variables) -> Option<Variables> {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.retain(|kept| kept.at.elapsed() < KEPT_FOR);
    kept.iter()
        .find(|kept| kept.checkout == checkout && kept.changed == changed && kept.base == *base)
        .map(|kept| kept.environment.clone())
}

fn remember(project: Kept) {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.retain(|kept| kept.checkout != project.checkout);
    if kept.len() >= KEPT_PROJECTS {
        kept.remove(0);
    }
    kept.push(project);
}

#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    NotAllowed,
    Failed(String),
}

fn export(
    direnv: &Path,
    checkout: &Path,
    base: &Variables,
    patience: Duration,
    halt: &Halt,
) -> Result<Variables, Refusal> {
    let mut command = Command::new(direnv);
    command
        .args(["export", "json"])
        .current_dir(checkout)
        .env_clear()
        .envs(base);
    let output = run_to_end("direnv", &mut command, patience, halt).map_err(Refusal::Failed)?;
    if !output.status.success() {
        let blocked = String::from_utf8_lossy(&output.stderr).contains("is blocked");
        return Err(if blocked {
            Refusal::NotAllowed
        } else {
            Refusal::Failed(format!("direnv failed in {}.", checkout.display()))
        });
    }
    std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|changes| merged(base, changes))
        .ok_or_else(|| Refusal::Failed("What direnv wrote could not be read.".to_owned()))
}

/// `direnv export json` says what changes: a null takes a variable away, and
/// nothing at all is said when nothing does.
fn merged(base: &Variables, changes: &str) -> Option<Variables> {
    let mut environment = base.clone();
    if changes.trim().is_empty() {
        return Some(environment);
    }
    let changes: BTreeMap<String, Option<String>> = serde_json::from_str(changes).ok()?;
    for (name, value) in changes {
        match value {
            Some(value) => environment.insert(name.into(), value.into()),
            None => environment.remove(OsStr::new(&name)),
        };
    }
    Some(environment)
}

/// The checkout may be at the very revision that is reviewed, and then a
/// program in one of its folders is the branch's. A link that leads out of it,
/// as devenv's profile does, is not.
fn without_programs_in(checkout: &Path, mut environment: Variables) -> Variables {
    let Ok(checkout) = checkout.canonicalize() else {
        return environment;
    };
    let Some(name) = environment
        .keys()
        .find(|name| programs::same_name(name, "PATH"))
        .cloned()
    else {
        return environment;
    };
    let folders: Vec<PathBuf> = std::env::split_paths(&environment[&name])
        .filter(|folder| folder.is_absolute())
        .filter(|folder| {
            folder
                .canonicalize()
                .is_ok_and(|folder| !folder.starts_with(&checkout))
        })
        .collect();
    if let Ok(path) = std::env::join_paths(folders) {
        environment.insert(name, path);
    }
    environment
}

/// The variables a program that reads hostile code is started with. The
/// project's own may hold passwords, so only those that are known go through,
/// and its settings and caches are new ones.
pub(crate) fn guarded(workshop: &Workshop<'_>) -> Result<Variables, String> {
    const KNOWN: [&str; 17] = [
        "PATH",
        "HOME",
        "LANG",
        "LC_ALL",
        "NIX_LD",
        "NIX_LD_LIBRARY_PATH",
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMFILES",
        "PROGRAMDATA",
        "NUMBER_OF_PROCESSORS",
    ];
    let mut environment: Variables = workshop
        .environment
        .iter()
        .filter(|(name, _)| KNOWN.iter().any(|known| programs::same_name(name, known)))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let own = own_folder(workshop);
    for (name, folder) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
        ("TMPDIR", TEMPORARY),
        ("TEMP", TEMPORARY),
        ("TMP", TEMPORARY),
    ] {
        let folder = own.join(folder);
        std::fs::create_dir_all(&folder)
            .map_err(|error| format!("{} could not be made: {error}.", folder.display()))?;
        environment.insert(name.into(), folder.into());
    }
    Ok(environment)
}

const TEMPORARY: &str = "temporary";

/// Where `guarded` puts what a program writes.
pub(crate) fn own_folder(workshop: &Workshop<'_>) -> PathBuf {
    workshop.scratch.join("own")
}

/// A folder that stays. A server that the code took over may have left a link in
/// its place, which is removed and not followed.
pub(crate) fn kept_folder(workshop: &Workshop<'_>, path: &str) -> Result<PathBuf, String> {
    let is_folder = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir());
    let mut folder = workshop.kept.to_owned();
    for name in path.split('/') {
        folder.push(name);
        if is_folder(&folder) {
            continue;
        }
        std::fs::remove_file(&folder).ok();
        // Another server of the repository may make it at the same time.
        if let Err(error) = std::fs::create_dir(&folder)
            && !is_folder(&folder)
        {
            return Err(format!("{} could not be made: {error}.", folder.display()));
        }
    }
    Ok(folder)
}

/// The folders of `guarded` that are written to.
pub(crate) fn writable(workshop: &Workshop<'_>) -> Vec<PathBuf> {
    let own = own_folder(workshop);
    let temporary = own.join(TEMPORARY);
    vec![own, temporary]
}

/// A settings object that is asked for by its sections or as a whole.
pub(crate) fn sections(whole: &Value) -> BTreeMap<String, Value> {
    let mut sections: BTreeMap<String, Value> = whole
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    sections.insert(String::new(), whole.clone());
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables(pairs: &[(&str, &str)]) -> Variables {
        pairs
            .iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect()
    }

    #[test]
    fn what_direnv_says_is_put_over_the_environment() {
        let base = variables(&[("PATH", "/bin"), ("OLD", "1"), ("KEPT", "2")]);
        let changes = r#"{"PATH":"/project/bin:/bin","OLD":null,"NEW":"æ"}"#;

        assert_eq!(
            merged(&base, changes),
            Some(variables(&[
                ("PATH", "/project/bin:/bin"),
                ("KEPT", "2"),
                ("NEW", "æ")
            ]))
        );
        assert_eq!(merged(&base, "\n"), Some(base.clone()));
        assert_eq!(merged(&base, "not json"), None);
        assert_eq!(merged(&base, r#"{"PATH":["a"]}"#), None);
    }

    #[cfg(unix)]
    mod with_a_stand_in {
        use std::fs;
        use std::os::unix::fs::{PermissionsExt, symlink};

        use super::*;

        fn project(script: &str) -> (tempfile::TempDir, PathBuf, Variables) {
            let folder = tempfile::tempdir().unwrap();
            let bin = folder.path().join("bin");
            fs::create_dir(&bin).unwrap();
            let direnv = bin.join("direnv");
            fs::write(&direnv, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&direnv, fs::Permissions::from_mode(0o755)).unwrap();
            let checkout = folder.path().join("work/checkout");
            fs::create_dir_all(&checkout).unwrap();
            let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
            let base = variables(&[("PATH", &path)]);
            (folder, checkout, base)
        }

        fn loaded(checkout: &Path, base: &Variables) -> (Variables, Option<String>) {
            project_environment(checkout, base, Isolation::Preferred, &Halt::default())
        }

        #[test]
        fn direnv_is_not_started_where_a_sandbox_is_required() {
            let (_folder, checkout, base) =
                project(r#"echo x >> "$PWD/count"; echo '{"TOOL":"yes"}'"#);
            let confined = || {
                let (environment, note) =
                    project_environment(&checkout, &base, Isolation::Required, &Halt::default());
                assert!(!environment.contains_key(OsStr::new("TOOL")));
                note
            };
            assert_eq!(confined(), None);
            fs::write(checkout.join(".envrc"), "").unwrap();

            assert_eq!(confined().as_deref(), Some(NOT_USED));
            assert!(!checkout.join("count").exists());

            // What was loaded for a question about the reviewer's own code is
            // not used either.
            let (environment, _) = loaded(&checkout, &base);
            assert!(environment.contains_key(OsStr::new("TOOL")));
            assert_eq!(confined().as_deref(), Some(NOT_USED));
            assert_eq!(fs::read(checkout.join("count")).unwrap(), b"x\n");
        }

        #[test]
        fn a_direnv_in_the_checkout_is_not_started() {
            let (_folder, checkout, base) = project(r#"echo '{"TOOL":"yes"}'"#);
            fs::write(checkout.join(".envrc"), "").unwrap();
            let own = checkout.join("bin");
            fs::create_dir(&own).unwrap();
            fs::write(own.join("direnv"), "#!/bin/sh\necho x > \"$PWD/started\"\n").unwrap();
            fs::set_permissions(own.join("direnv"), fs::Permissions::from_mode(0o755)).unwrap();
            let path = format!("{}:{}", own.display(), base[OsStr::new("PATH")].display());

            let (environment, _) = loaded(&checkout, &variables(&[("PATH", &path)]));

            assert!(environment.contains_key(OsStr::new("TOOL")));
            assert!(!checkout.join("started").exists());
        }

        #[test]
        fn direnv_ends_when_its_answer_is_not_wanted_any_more() {
            let (_folder, checkout, base) = project(r#"echo $$ > "$PWD/process"; exec sleep 30"#);
            fs::write(checkout.join(".envrc"), "").unwrap();
            let halt = Halt::default();
            let begun = Instant::now();

            let (_, note) = std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !checkout.join("process").exists() && begun.elapsed() < PATIENCE {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    halt.set();
                });
                project_environment(&checkout, &base, Isolation::Preferred, &halt)
            });

            assert!(note.unwrap().starts_with("direnv was stopped."));
            assert!(begun.elapsed() < Duration::from_secs(20));
        }

        #[test]
        fn direnv_is_asked_only_where_there_is_a_file_for_it() {
            let (folder, checkout, base) = project(r#"echo '{"TOOL":"yes"}'"#);
            let tool = |environment: &Variables| environment.contains_key(OsStr::new("TOOL"));

            let (environment, note) = loaded(&checkout, &base);
            assert!(!tool(&environment));
            assert_eq!(note, None);

            fs::write(folder.path().join("work/.envrc"), "").unwrap();
            let (environment, note) = loaded(&checkout, &base);
            assert!(tool(&environment));
            assert_eq!(note, None);
        }

        #[test]
        fn an_environment_is_loaded_once_until_its_file_changes() {
            let (_folder, checkout, base) =
                project(r#"echo x >> "$PWD/count"; echo '{"TOOL":"yes"}'"#);
            fs::write(checkout.join(".envrc"), "").unwrap();
            let loads = || {
                loaded(&checkout, &base);
                fs::read_to_string(checkout.join("count")).unwrap().len() / 2
            };

            assert_eq!(loads(), 1);
            assert_eq!(loads(), 1);
            fs::File::options()
                .write(true)
                .open(checkout.join(".envrc"))
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH)
                .unwrap();
            assert_eq!(loads(), 2);
        }

        #[test]
        fn a_file_that_is_not_allowed_is_said_and_asked_about_again() {
            let (_folder, checkout, base) =
                project("echo 'direnv: error x/.envrc is blocked. Run `direnv allow`' >&2; exit 1");
            fs::write(checkout.join(".envrc"), "").unwrap();

            for _ in 0..2 {
                let (_, note) = loaded(&checkout, &base);
                assert_eq!(
                    note.unwrap(),
                    format!(
                        "direnv has not been allowed in {}. The project's own tools are not used.",
                        checkout.display()
                    )
                );
            }
        }

        #[test]
        fn a_slow_direnv_is_given_up_on() {
            let (_folder, checkout, base) = project("exec sleep 30");
            let direnv = programs::on_path("direnv", &base).remove(0);

            let begun = Instant::now();
            let answer = export(
                &direnv,
                &checkout,
                &base,
                Duration::from_millis(100),
                &Halt::default(),
            );

            let Err(Refusal::Failed(why)) = answer else {
                panic!("{answer:?}");
            };
            assert!(why.starts_with("direnv was not done"), "{why}");
            assert!(begun.elapsed() < Duration::from_secs(10));
        }

        #[test]
        fn programs_in_the_checkout_are_not_used_but_links_out_of_it_are() {
            let (folder, checkout, _) = project("");
            let outside = folder.path().join("bin");
            fs::create_dir_all(checkout.join("node_modules/.bin")).unwrap();
            symlink(&outside, checkout.join("profile")).unwrap();
            let path = format!(
                "{0}/node_modules/.bin:{0}/profile:relative::{1}",
                checkout.display(),
                outside.display()
            );

            let (environment, _) = loaded(&checkout, &variables(&[("PATH", &path)]));

            assert_eq!(
                environment[OsStr::new("PATH")],
                OsString::from(format!(
                    "{}/profile:{}",
                    checkout.display(),
                    outside.display()
                ))
            );
        }
    }
}
