use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::Start;

/// The system refused to run the program, which is named.
#[derive(Debug)]
pub struct LaunchError {
    program: PathBuf,
    why: std::io::Error,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} could not be started: {}",
            self.program.display(),
            self.why
        )
    }
}

impl std::error::Error for LaunchError {}

#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Returns when the program runs, or could not be started. It is a process
/// group of its own, so what ends Proofread in a terminal does not end it, and
/// it holds nothing of Proofread's: no input, no output and no directory.
pub fn launch(
    start: &Start,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<(), LaunchError> {
    let mut command = Command::new(&start.program);
    command
        .args(&start.arguments)
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let home = ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|name| crate::variable(environment, name));
    if let Some(home) = home.map(PathBuf::from).filter(|home| home.is_dir()) {
        command.current_dir(home);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    // A group of its own here too, and no console window for a program that
    // is a script, as `code.cmd` is.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        &mut command,
        CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW,
    );
    let failed = |why| LaunchError {
        program: start.program.clone(),
        why,
    };
    let mut child = command.spawn().map_err(failed)?;
    // Whoever starts a program has to take its end, or it stays as a zombie.
    // Without the thread that is what happens, and the editor still runs.
    let _ = std::thread::Builder::new()
        .name("editor".to_owned())
        .stack_size(64 * 1024)
        .spawn(move || child.wait());
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn program(directory: &Path, text: &str) -> PathBuf {
        let file = directory.join("stand-in");
        std::fs::write(&file, text).expect("a program");
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).expect("executable");
        file
    }

    fn wait_for(what: &str, mut is_so: impl FnMut() -> bool) {
        let begun = Instant::now();
        while !is_so() {
            assert!(
                begun.elapsed() < Duration::from_secs(20),
                "waited for {what}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn environment(directory: &Path) -> BTreeMap<OsString, OsString> {
        let path = std::env::var_os("PATH").expect("a PATH");
        [
            ("PATH".into(), path),
            ("HOME".into(), directory.into()),
            ("ONLY".into(), "this".into()),
        ]
        .into()
    }

    #[test]
    fn the_program_gets_its_arguments_and_the_environment_and_leaves_no_zombie() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let directory = directory.path();
        let started = program(
            directory,
            "#!/bin/sh\necho noise; echo noise >&2\n\
             { printf '%s\\0' \"$@\"; pwd; echo \"$ONLY$CARGO_MANIFEST_DIR\"; \
             ps -o pgid= -p $$ | tr -d ' '; echo $$; } > \"$HOME/new\"\nmv \"$HOME/new\" \"$HOME/said\"\n",
        );
        let start = Start {
            program: started,
            arguments: vec!["a b".into(), "$(id)\n".into()],
        };
        launch(&start, &environment(directory)).expect("it starts");
        let said = directory.join("said");
        wait_for("what it was given", || said.exists());
        let said = std::fs::read_to_string(said).expect("what it was given");
        let (arguments, rest) = said.rsplit_once('\0').expect("the arguments");
        assert_eq!(arguments, "a b\0$(id)\n");
        let rest: Vec<&str> = rest.lines().collect();
        let home = directory.canonicalize().expect("the directory");
        assert_eq!(Path::new(rest[0]), home);
        assert_eq!(rest[1], "this");
        assert_eq!(rest[2], rest[3], "a process group of its own");
        let process = Path::new("/proc").join(rest[3]);
        wait_for("its end to be taken", || !process.exists());
    }

    #[test]
    fn a_program_that_runs_on_is_not_waited_for() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let directory = directory.path();
        let started = program(
            directory,
            "#!/bin/sh\n: > \"$HOME/runs\"\n\
             while [ ! -e \"$HOME/end\" ] && [ -d \"$HOME\" ]; do sleep 0.02; done\n: > \"$HOME/ended\"\n",
        );
        let start = Start {
            program: started,
            arguments: Vec::new(),
        };
        launch(&start, &environment(directory)).expect("it starts");
        wait_for("it to run", || directory.join("runs").exists());
        assert!(!directory.join("ended").exists());
        std::fs::write(directory.join("end"), "").expect("let it end");
        wait_for("its end", || directory.join("ended").exists());
    }

    #[test]
    fn a_program_that_does_not_start_is_named() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let start = Start {
            program: program(directory.path(), "#!/not/there\n"),
            arguments: Vec::new(),
        };
        let error = launch(&start, &environment(directory.path())).expect_err("no interpreter");
        assert!(
            error
                .to_string()
                .contains("stand-in could not be started: ")
        );
    }
}
