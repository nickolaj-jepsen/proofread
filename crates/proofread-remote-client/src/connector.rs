//! What starts the helper on a host and hands back its two ends.

use std::ffi::OsString;
use std::io::{BufRead as _, BufReader, Cursor, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use proofread_git::Problem;
use proofread_remote_protocol::build_id;

use crate::Alias;

/// How much of the connector's error output is kept to explain a failure.
const STDERR_KEPT: usize = 8 * 1024;

/// Starts the helper for a host: over ssh in the product, a process or a thread
/// in tests.
pub trait Connector: Send + Sync {
    /// Start a helper for `alias` and return its input and output.
    fn connect(&self, alias: &Alias) -> Result<Channel, Problem>;

    /// [`Self::connect`], telling `setup` when the host is set up first, as
    /// when the helper is installed. A connector that never sets a host up
    /// keeps this default.
    fn connect_reporting(&self, alias: &Alias, setup: &Setup<'_>) -> Result<Channel, Problem> {
        let _ = setup;
        self.connect(alias)
    }

    /// Remove the installed helper `build` from `alias`, because its hello
    /// named another build, so the next connect installs it afresh. Whether
    /// it was removed; a connector that installs nothing keeps this default.
    fn discard(&self, alias: &Alias, build: &str) -> bool {
        let _ = (alias, build);
        false
    }
}

impl<F> Connector for F
where
    F: Fn(&Alias) -> Result<Channel, Problem> + Send + Sync,
{
    fn connect(&self, alias: &Alias) -> Result<Channel, Problem> {
        self(alias)
    }
}

/// The two ends of a started helper, and the process that runs it, if any.
pub struct Channel {
    pub(crate) output: Box<dyn Read + Send>,
    pub(crate) input: Box<dyn Write + Send>,
    pub(crate) process: Option<Child>,
    pub(crate) stderr: Option<ErrorOutput>,
    /// The helper build started, which its hello must name; none for a
    /// helper that is not a file, which greets as [`Hello::current`].
    ///
    /// [`Hello::current`]: proofread_remote_protocol::Hello::current
    pub(crate) build: Option<String>,
}

/// What a started process says on its error output, kept to explain a
/// failure.
pub(crate) struct ErrorOutput {
    text: Arc<Mutex<String>>,
    /// Disconnected once the process's error output has ended.
    ended: mpsc::Receiver<()>,
}

impl ErrorOutput {
    /// What was said, once the output ends or `grace` has passed: a process
    /// that leaves its error output to a child (ssh's ControlPersist master)
    /// never ends it.
    pub(crate) fn read_within(self, grace: Duration) -> String {
        self.ended.recv_timeout(grace).ok();
        self.text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Channel {
    /// A helper that reads `input` and answers on `output`.
    pub fn new(output: impl Read + Send + 'static, input: impl Write + Send + 'static) -> Self {
        Self {
            output: Box::new(output),
            input: Box::new(input),
            process: None,
            stderr: None,
            build: None,
        }
    }

    /// A helper run by `command`, through its stdin and stdout. Its error
    /// output is kept to explain a failure, and the process is stopped when
    /// the connection ends.
    pub fn spawn(mut command: Command) -> Result<Self, Problem> {
        let program = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| Problem::new(format!("`{program}` could not be started: {error}")))?;
        let (Some(input), Some(output), Some(mut errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Problem::new(format!(
                "`{program}` has no standard streams."
            )));
        };
        let text = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&text);
        let (ending, ended) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _ending = ending;
            let mut buffer = [0_u8; 1024];
            while let Ok(read) = errors.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                let mut kept = kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if kept.len() < STDERR_KEPT {
                    kept.push_str(&String::from_utf8_lossy(&buffer[..read]));
                }
            }
        });
        Ok(Self {
            output: Box::new(output),
            input: Box::new(input),
            process: Some(child),
            stderr: Some(ErrorOutput { text, ended }),
            build: None,
        })
    }

    /// Stop the channel's process, if it runs in one, and reap it.
    fn stop(&mut self) {
        if let Some(mut child) = self.process.take() {
            child.kill().ok();
            child.wait().ok();
        }
    }
}

/// Told when a connect sets its host up before starting the helper, by
/// installing it, so the app can say so while that runs.
pub struct Setup<'a> {
    begin: &'a (dyn Fn() + Sync),
}

impl<'a> Setup<'a> {
    /// Call `begin` when the host is being set up.
    pub fn new(begin: &'a (dyn Fn() + Sync)) -> Self {
        Self { begin }
    }

    /// Tell no one.
    pub fn quiet() -> Setup<'static> {
        Setup { begin: &|| {} }
    }

    /// The host is being set up: the connect will take longer than usual.
    pub fn begin(&self) {
        (self.begin)();
    }
}

/// Starts the helper with the system's `ssh`, non-interactively, installing it
/// first when the host does not have this build.
///
/// Every ssh runs as `ssh -o BatchMode=yes -o ConnectTimeout=15
/// -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -T -- <alias> <command>`:
/// a host that does not answer is given up on after 15 seconds, and a link that
/// goes quiet ends the connection within 45, so no read waits on a dead one.
///
/// The helper is installed as
/// `${XDG_CACHE_HOME:-~/.cache}/proofread/remote/proofread-remote-<build id>`,
/// the [`build_id`] of the local helper file:
///
/// 1. `sh -c '<start>' proofread-remote <build id>` checks `uname -sm`,
///    deletes the folder's other `proofread-remote-*` files, and runs the
///    helper when it is there; when it is not, it says so and exits.
/// 2. `sh -c '<upload>' proofread-remote <build id> <size>` reads the helper
///    on its input into a temporary file in that folder, checks its size and
///    renames it into place, so no connect ever finds a partial helper.
/// 3. The start command again.
///
/// The start command also deletes temporary uploads (`.proofread-remote-*`)
/// more than a day old, which an upload cut short by a lost link leaves. A
/// helper whose hello names another build than its file name says is removed by
/// `sh -c '<discard>' proofread-remote <build id>` and installed afresh once.
///
/// The alias comes after `--`. Each command is fixed text, a script in single
/// quotes holding no quote or backslash, then the build id and size, which
/// hold only letters, digits and `.-`. So it reads the same under sh, bash, zsh
/// and fish as the remote login shell, and no path or other read argument
/// ever reaches a shell: those travel inside the protocol.
pub struct SshConnector {
    ssh: OsString,
    helper: PathBuf,
}

/// What the start command found.
enum Started {
    /// The helper runs, and its hello is on the channel.
    Helper(Channel),
    /// This build is not installed.
    Missing,
    /// The host's `uname -sm`, which this helper cannot run on.
    Unsupported(String),
}

/// What the start and upload commands print first, before the helper speaks.
const SAID: &str = "proofread-install: ";

/// Where the helper goes, in `$d`, and its path for build `$1`, in `$h`.
const PLACE: &str = "case $XDG_CACHE_HOME in /*) c=$XDG_CACHE_HOME ;; *) c=$HOME/.cache ;; esac; \
     d=$c/proofread/remote; h=$d/proofread-remote-$1; mkdir -p \"$d\" || exit 1; ";

/// Check the system, remove other builds, and run this one if it is there.
const START: &str = "s=$(uname -sm); \
     if [ \"$s\" = \"Linux x86_64\" ]; then :; else echo \"proofread-install: unsupported $s\"; exit 0; fi; \
     PLACE\
     for f in \"$d\"/proofread-remote-*; do \
     if [ \"$f\" = \"$h\" ]; then :; elif [ -f \"$f\" ]; then rm -f \"$f\"; fi; done; \
     find \"$d\"/. -name . -o -prune -name \".proofread-remote-*\" -type f -mtime +0 -exec rm -f {} + 2>/dev/null; \
     if [ -f \"$h\" ] && [ -x \"$h\" ]; then exec \"$h\"; fi; \
     echo \"proofread-install: missing\"";

/// Remove the installed helper `$1`, whose file is not the build its name says.
const DISCARD: &str = "PLACE\
     if [ -f \"$h\" ]; then rm -f \"$h\"; fi; echo \"proofread-install: discarded\"";

/// Write the helper read on input to a temporary file, check that all `$2`
/// bytes came, and rename it into place. A failure leaves no temporary file.
const UPLOAD: &str = "PLACE\
     t=$d/.proofread-remote-$1.$$; clean() { rm -f \"$t\"; }; trap clean EXIT; trap exit HUP INT TERM; \
     cat > \"$t\" || exit 1; n=$(wc -c < \"$t\"); \
     if [ \"$n\" -eq \"$2\" ]; then :; else echo \"proofread-install: $n of $2 bytes arrived\" >&2; exit 1; fi; \
     chmod 755 \"$t\" && mv -f \"$t\" \"$h\" && echo \"proofread-install: installed\"";

/// The longest first line read from the start command: a hello is far
/// shorter.
const FIRST_LINE_MAX: u64 = 64 * 1024;

/// The first protocol line, and the rest of the output after it.
type FirstLine = (Vec<u8>, BufReader<Box<dyn Read + Send>>);

/// How much output, in bytes and in lines, is skipped before the install
/// marker or the hello: what a login shell's startup files print.
const BANNER_MAX: (usize, usize) = (64 * 1024, 100);

/// Read past a banner to the first line the start command says: the install
/// marker or the helper's hello. Nothing at the end of the output gives an
/// empty line, for the connection to explain from how ssh exited; more than
/// [`BANNER_MAX`] of something else gives `None`.
fn first_protocol_line(output: Box<dyn Read + Send>) -> std::io::Result<Option<FirstLine>> {
    let mut output = BufReader::new(output);
    let (mut bytes, mut lines) = (0, 0);
    loop {
        let mut line = Vec::new();
        let read = output
            .by_ref()
            .take(FIRST_LINE_MAX)
            .read_until(b'\n', &mut line)?;
        bytes += read;
        lines += 1;
        if read == 0 || line.starts_with(SAID.as_bytes()) || line.starts_with(b"{\"protocol\"") {
            return Ok(Some((line, output)));
        }
        if bytes > BANNER_MAX.0 || lines > BANNER_MAX.1 {
            return Ok(None);
        }
    }
}

/// How long the start command has to print its first line.
const START_DEADLINE: Duration = Duration::from_secs(30);

impl SshConnector {
    /// Install and run the helper file `helper` on the host through the `ssh`
    /// program named.
    pub fn new(ssh: impl Into<OsString>, helper: impl Into<PathBuf>) -> Self {
        Self {
            ssh: ssh.into(),
            helper: helper.into(),
        }
    }

    /// The program and helper this build uses: `ssh`, and `proofread-remote`
    /// beside the running executable, unless the environment names others
    /// through `PROOFREAD_SSH` and `PROOFREAD_REMOTE_HELPER` (the Nix wrapper
    /// names the static helper it ships).
    pub fn from_environment() -> Self {
        let ssh = std::env::var_os("PROOFREAD_SSH")
            .filter(|ssh| !ssh.is_empty())
            .unwrap_or_else(|| "ssh".into());
        let helper = std::env::var_os("PROOFREAD_REMOTE_HELPER")
            .filter(|helper| !helper.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let executable = std::env::current_exe().ok()?;
                Some(executable.parent()?.join("proofread-remote"))
            })
            .unwrap_or_else(|| PathBuf::from("proofread-remote"));
        Self::new(ssh, helper)
    }

    /// `ssh <options> -- <alias> sh -c '<script>' proofread-remote <words>`.
    fn command(&self, alias: &Alias, script: &str, words: &[&str]) -> Command {
        let script = script.replace("PLACE", PLACE);
        let mut line = format!("sh -c '{script}' proofread-remote");
        for word in words {
            line.push(' ');
            line.push_str(word);
        }
        let mut command = Command::new(&self.ssh);
        command
            .args(SSH_OPTIONS)
            .args(["-T", "--"])
            .arg(alias.as_str())
            .arg(line);
        command
    }

    /// Run the start command: the helper, or why it did not run.
    fn start(&self, alias: &Alias, build: &str) -> Result<Started, Problem> {
        let mut channel = Channel::spawn(self.command(alias, START, &[build]))?;
        let output = std::mem::replace(&mut channel.output, Box::new(std::io::empty()));
        let (sender, first) = mpsc::channel();
        std::thread::spawn(move || {
            sender.send(first_protocol_line(output)).ok();
        });
        let (line, output) = match first.recv_timeout(START_DEADLINE) {
            Ok(Ok(Some(read))) => read,
            Ok(Ok(None)) => {
                channel.stop();
                return Err(Problem::new(format!(
                    "{alias} printed too much before the helper started: check what its shell \
                     startup files print."
                )));
            }
            Ok(Err(error)) => {
                channel.stop();
                return Err(Problem::new(format!("Can't reach {alias}: {error}.")));
            }
            Err(_) => {
                channel.stop();
                return Err(Problem::new(format!(
                    "Can't reach {alias}: no answer within {} seconds.",
                    START_DEADLINE.as_secs()
                )));
            }
        };
        let text = String::from_utf8_lossy(&line);
        if let Some(said) = text.trim_end().strip_prefix(SAID) {
            let said = said.to_owned();
            channel.stop();
            return match said.strip_prefix("unsupported ") {
                Some(system) => Ok(Started::Unsupported(system.chars().take(80).collect())),
                None => Ok(Started::Missing),
            };
        }
        // The helper's hello, or nothing when the command failed: the
        // connection reads it, and explains a failure from how ssh exited.
        channel.output = Box::new(Cursor::new(line).chain(output));
        channel.build = Some(build.to_owned());
        Ok(Started::Helper(channel))
    }

    /// Run the upload command with the helper's bytes as its input.
    fn upload(&self, alias: &Alias, build: &str, helper: &[u8]) -> Result<(), Problem> {
        let size = helper.len().to_string();
        let mut command = self.command(alias, UPLOAD, &[build, &size]);
        let not_installed = |reason: String| {
            Problem::new(format!(
                "Proofread's helper could not be installed on {alias}: {reason}"
            ))
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| not_installed(format!("ssh could not be started: {error}.")))?;
        let Some(mut input) = child.stdin.take() else {
            return Err(not_installed("ssh has no input.".to_owned()));
        };
        let output = std::thread::scope(|scope| {
            // Written beside the wait, so ssh's output never fills while its
            // input is still being written.
            scope.spawn(move || {
                input.write_all(helper).ok();
            });
            child.wait_with_output()
        })
        .map_err(|error| not_installed(format!("{error}.")))?;
        let said = String::from_utf8_lossy(&output.stdout);
        if output.status.success()
            && said
                .lines()
                .any(|line| line == "proofread-install: installed")
        {
            return Ok(());
        }
        let errors = String::from_utf8_lossy(&output.stderr);
        let errors = errors.trim();
        Err(not_installed(if errors.is_empty() {
            format!("the upload ended with {}.", output.status)
        } else {
            errors.chars().take(STDERR_KEPT).collect()
        }))
    }
}

impl Connector for SshConnector {
    fn discard(&self, alias: &Alias, build: &str) -> bool {
        shell_neutral(build)
            && self
                .command(alias, DISCARD, &[build])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .is_ok_and(|output| {
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout)
                            .lines()
                            .any(|line| line == "proofread-install: discarded")
                })
    }

    fn connect(&self, alias: &Alias) -> Result<Channel, Problem> {
        self.connect_reporting(alias, &Setup::quiet())
    }

    fn connect_reporting(&self, alias: &Alias, setup: &Setup<'_>) -> Result<Channel, Problem> {
        let helper = std::fs::read(&self.helper).map_err(|error| {
            Problem::new(format!(
                "Proofread's helper `{}` could not be read: {error}.",
                self.helper.display()
            ))
        })?;
        let build = build_id(helper.as_slice())
            .map_err(|error| Problem::new(format!("The helper could not be read: {error}.")))?;
        if !shell_neutral(&build) {
            return Err(Problem::new(format!(
                "The helper's build `{build}` may hold only letters, digits and `._/=-`."
            )));
        }
        let unsupported = |system: String| {
            Problem::new(format!("Proofread can't run on {alias} yet ({system})."))
        };
        match self.start(alias, &build)? {
            Started::Helper(channel) => return Ok(channel),
            Started::Unsupported(system) => return Err(unsupported(system)),
            Started::Missing => {}
        }
        setup.begin();
        self.upload(alias, &build, &helper)?;
        match self.start(alias, &build)? {
            Started::Helper(channel) => Ok(channel),
            Started::Unsupported(system) => Err(unsupported(system)),
            Started::Missing => Err(Problem::new(format!(
                "Proofread's helper could not be installed on {alias}: it was written, then \
                 not found."
            ))),
        }
    }
}

/// ssh's options: never prompt, and give up on a host or a link that does not
/// answer.
const SSH_OPTIONS: [&str; 8] = [
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=15",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
];

/// Whether `word` reads the same in every shell: one word, of letters,
/// digits and `._/=-`.
fn shell_neutral(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with('-')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '=' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_reads_the_same_in_every_shell() {
        let connector = SshConnector::new("ssh", "/opt/helper");
        let alias = Alias::new("host").expect("an alias");
        for (script, words) in [
            (START, vec!["0.1.0-0123456789abcdef"]),
            (UPLOAD, vec!["0.1.0-0123456789abcdef", "123"]),
            (DISCARD, vec!["0.1.0-0123456789abcdef"]),
        ] {
            let command = connector.command(&alias, script, &words);
            let line = command
                .get_args()
                .last()
                .and_then(|line| line.to_str())
                .expect("a command line")
                .to_owned();
            let (quoted, rest) = line
                .strip_prefix("sh -c '")
                .and_then(|line| line.split_once("' "))
                .expect("a script in single quotes");
            // Inside single quotes only a quote ends them, and fish also reads
            // a backslash; neither appears, so every shell passes the script
            // to sh as it is.
            assert!(!quoted.contains(['\'', '\\', '!']), "{quoted}");
            assert!(!quoted.contains("PLACE"), "{quoted}");
            assert!(rest.split(' ').all(shell_neutral), "{rest}");
        }
    }

    #[test]
    fn a_build_id_a_shell_would_read_is_refused() {
        assert!(shell_neutral("0.1.0-0123456789abcdef"));
        for word in ["a b", "x;y", "$(y)", "-oX", "", "a'b"] {
            assert!(!shell_neutral(word), "{word:?}");
        }
    }
}
