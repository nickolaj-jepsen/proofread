//! What starts the helper on a host and hands back its two ends.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use proofread_git::Problem;

use crate::Alias;

/// How much of the connector's error output is kept to explain a failure.
const STDERR_KEPT: usize = 8 * 1024;

/// Starts the helper for a host: over ssh in the product, a process or a thread
/// in tests.
pub trait Connector: Send + Sync {
    /// Start a helper for `alias` and return its input and output.
    fn connect(&self, alias: &Alias) -> Result<Channel, Problem>;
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
        })
    }
}

/// Starts the helper with the system's `ssh`, non-interactively:
/// `ssh -o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=15
/// -o ServerAliveCountMax=3 -T -- <alias> <helper>`. A host that does not
/// answer is given up on after 15 seconds, and a link that goes quiet ends the
/// connection within 45, so no read waits on a dead one.
///
/// The alias comes after `--`, and the helper's command is the only text the
/// remote shell reads. It is checked to hold nothing a shell treats specially,
/// so it means the same under sh, bash, zsh and fish.
pub struct SshConnector {
    ssh: OsString,
    helper: String,
}

impl SshConnector {
    /// Run `helper` on the host through the `ssh` program named.
    pub fn new(ssh: impl Into<OsString>, helper: impl Into<String>) -> Self {
        Self {
            ssh: ssh.into(),
            helper: helper.into(),
        }
    }

    /// The program and helper this build runs: `ssh` and `proofread-remote`,
    /// unless development replaces them through `PROOFREAD_SSH` and
    /// `PROOFREAD_REMOTE_HELPER`.
    pub fn from_environment() -> Self {
        let ssh = std::env::var_os("PROOFREAD_SSH")
            .filter(|ssh| !ssh.is_empty())
            .unwrap_or_else(|| "ssh".into());
        let helper = std::env::var("PROOFREAD_REMOTE_HELPER")
            .ok()
            .filter(|helper| !helper.is_empty())
            .unwrap_or_else(|| "proofread-remote".to_owned());
        Self::new(ssh, helper)
    }
}

impl Connector for SshConnector {
    fn connect(&self, alias: &Alias) -> Result<Channel, Problem> {
        if !shell_neutral(&self.helper) {
            return Err(Problem::new(format!(
                "The helper's path `{}` may hold only letters, digits and `._/=-`.",
                self.helper
            )));
        }
        let mut command = Command::new(&self.ssh);
        command
            .args(SSH_OPTIONS)
            .args(["-T", "--"])
            .arg(alias.as_str())
            .arg(&self.helper);
        Channel::spawn(command)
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

/// Whether `command` reads the same in every shell: one word, of letters,
/// digits and `._/=-`.
fn shell_neutral(command: &str) -> bool {
    !command.is_empty()
        && !command.starts_with('-')
        && command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '=' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_path_a_shell_would_read_is_refused_before_ssh_runs() {
        let alias = Alias::new("localhost").expect("an alias");
        for helper in ["/opt/p r/helper", "/x;touch y", "$(touch y)", "-oX", ""] {
            let connector = SshConnector::new("/nonexistent/ssh", helper);
            let problem = connector
                .connect(&alias)
                .err()
                .unwrap_or_else(|| panic!("{helper:?} is refused"));
            assert!(problem.message().contains("may hold only"), "{problem}");
        }
    }
}
