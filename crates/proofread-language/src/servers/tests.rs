use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::environment::{Variables, kept_folder};
use super::*;
use crate::sandbox::Sandbox;
use crate::session::Times;
use crate::{Ask, Languages, Place, Progress, Question, Tree};

/// Says of itself where it was started: `seen` is not there in the sandbox.
const STAND_IN: &str = r#"#!/bin/sh
name=${0##*/}
if [ -e "$ROOT/seen" ]; then
    where=outside
    echo "$name $*" >> "$ROOT/marks"
else
    where=inside
fi
case "$name $*" in
    "direnv export json") echo '{}' ;;
    *" --version" | "gopls version") echo "Version 7.0.0" ;;
    "go env GOROOT") echo /nowhere ;;
    "rustc -vV") echo "host: x86_64-unknown-linux-gnu" ;;
    "rustc --print"*) echo /nowhere; echo unix ;;
    "cargo metadata"*) echo '{"packages":[]}' ;;
    *) echo "$name was started $where" >&2; exit 1 ;;
esac
"#;

/// What was run while the server was prepared, what ran outside the sandbox and
/// why there was no answer.
fn started(isolation: Isolation, language: Language) -> Option<(BTreeSet<String>, String, String)> {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let (bin, checkout) = (root.join("bin"), root.join("checkout"));
    for folder in [&bin, &checkout, &root.join("home")] {
        fs::create_dir(folder).unwrap();
    }
    fs::write(root.join("seen"), "").unwrap();
    fs::write(checkout.join(".envrc"), "").unwrap();
    for name in [
        "direnv",
        "rustc",
        "cargo",
        "rust-analyzer",
        "tsc",
        "ty",
        "go",
        "gopls",
    ] {
        let program = bin.join(name);
        let script = STAND_IN.replace("$ROOT", root.to_str().unwrap());
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::var_os("PATH").unwrap();
    let path = std::iter::once(bin).chain(std::env::split_paths(&path));
    let environment = Variables::from([
        ("PATH".into(), std::env::join_paths(path).unwrap()),
        ("HOME".into(), root.join("home").into()),
    ]);
    if Sandbox::find(&environment, None).is_none() {
        eprintln!("SKIPPED: bwrap is not installed, or does not work here");
        return None;
    }

    let tools = Arc::new(Mutex::new(BTreeSet::new()));
    let seen = Arc::clone(&tools);
    let languages = Languages::with(
        root.join("cache"),
        environment,
        None,
        Box::new(move |language, workshop| {
            let run = |tool: Tool| {
                let name = tool.program.file_name().unwrap().to_str().unwrap();
                seen.lock().unwrap().insert(name.to_owned());
                (workshop.run)(tool)
            };
            prepare(
                language,
                &Workshop {
                    run: &run,
                    ..*workshop
                },
            )
        }),
        Times::default(),
    );
    let path = match language {
        Language::Rust => "a.rs",
        Language::TypeScript => "a.ts",
        Language::Python => "a.py",
        Language::Go => "a.go",
    };
    let ask = Ask {
        tree: Tree {
            repository: "one".to_owned(),
            id: "tree".to_owned(),
        },
        question: Question::Definition(Place {
            path: path.to_owned(),
            line: 1,
            column: 0,
        }),
        checkout: Some(checkout),
        programs: BTreeMap::new(),
        isolation,
        first: Vec::new(),
    };
    let end = Instant::now() + Duration::from_secs(60);
    let failure = loop {
        let progress = languages.ask(&ask, move |tree| {
            for name in [path, "Cargo.toml", "go.mod"] {
                fs::write(tree.join(name), "a\n").map_err(|error| error.to_string())?;
            }
            Ok(())
        });
        match progress {
            Progress::Failed(failure) => break format!("{failure:?}"),
            progress => assert!(Instant::now() < end, "{progress:?}"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let outside = fs::read_to_string(root.join("marks")).unwrap_or_default();
    let tools = tools.lock().unwrap().clone();
    Some((tools, outside, failure))
}

const ALL: [(Language, &[&str], &str); 4] = [
    (
        Language::Rust,
        &["cargo", "rust-analyzer", "rustc"],
        "rust-analyzer",
    ),
    (Language::TypeScript, &["tsc"], "tsc"),
    (Language::Python, &["ty"], "ty"),
    (Language::Go, &["go", "gopls"], "gopls"),
];

#[test]
fn nothing_is_started_outside_the_sandbox_where_one_is_required() {
    for (language, programs, server) in ALL {
        let Some((tools, outside, failure)) = started(Isolation::Required, language) else {
            return;
        };
        assert_eq!(outside, "");
        assert!(tools.iter().eq(programs), "{tools:?}");
        let started = format!("{server} was started inside");
        assert!(failure.contains(&started), "{failure}");
    }
}

#[test]
fn only_direnv_is_started_outside_the_sandbox_for_the_reviewers_own_code() {
    for (language, _, server) in ALL {
        let Some((_, outside, failure)) = started(Isolation::Preferred, language) else {
            return;
        };
        assert_eq!(outside, "direnv export json\n");
        let started = format!("{server} was started inside");
        assert!(failure.contains(&started), "{failure}");
    }
}

fn workshop<'a>(
    folder: &'a Path,
    environment: &'a Variables,
    isolation: Isolation,
    halt: &'a Halt,
) -> Workshop<'a> {
    Workshop {
        tree: folder,
        scratch: folder,
        kept: folder,
        environment,
        checkout: Some(folder),
        program: None,
        isolation,
        halt,
        run: &|_| Err("Nothing runs here.".to_owned()),
    }
}

#[test]
fn a_server_that_is_only_in_the_direnv_environment_is_explained() {
    let folder = tempfile::tempdir().unwrap();
    let (environment, halt) = (Variables::new(), Halt::default());
    let workshop = workshop(folder.path(), &environment, Isolation::Required, &halt);
    let failure = || prepare(Language::Python, &workshop).err();
    assert!(matches!(failure(), Some(Failure::NoServer { .. })));

    fs::write(folder.path().join(".envrc"), "").unwrap();
    assert_eq!(
        failure(),
        Some(Failure::Other(
            "ty or zuban was not found. The project's direnv environment is not used for a pull \
             request. Install it outside the project, or choose a program in Settings."
                .to_owned()
        ))
    );
    // A tool that the server needs is not one of those that can be chosen.
    let server = folder.path().join("gopls");
    fs::write(&server, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();
    let workshop = Workshop {
        program: Some(&server),
        run: &|_| {
            Ok(Output {
                status: std::process::ExitStatus::default(),
                stdout: b"v0.24.0".to_vec(),
                stderr: Vec::new(),
            })
        },
        ..workshop
    };
    let Some(Failure::Other(problem)) = prepare(Language::Go, &workshop).err() else {
        panic!("go is not on the PATH");
    };
    assert!(problem.starts_with("go was not found. "), "{problem}");
    assert!(!problem.contains("Settings"), "{problem}");
}

#[test]
fn a_link_in_place_of_a_folder_that_stays_is_removed_and_not_followed() {
    let folder = tempfile::tempdir().unwrap();
    let (kept, home) = (folder.path().join("kept"), folder.path().join("home"));
    fs::create_dir(&kept).unwrap();
    fs::create_dir(&home).unwrap();
    symlink(&home, kept.join("cache")).unwrap();
    let (environment, halt) = (Variables::new(), Halt::default());
    let workshop = workshop(&kept, &environment, Isolation::Required, &halt);

    let made = kept_folder(&workshop, "cache/ty").unwrap();

    assert_eq!(made, kept.join("cache/ty"));
    assert!(
        made.canonicalize()
            .unwrap()
            .starts_with(kept.canonicalize().unwrap())
    );
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    fs::write(made.join("file"), "").unwrap();
    assert_eq!(kept_folder(&workshop, "cache/ty"), Ok(made.clone()));
    assert!(made.join("file").exists());
}
