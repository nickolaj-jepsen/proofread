//! Programs that are ended with everything they started, as far as the system
//! lets that be done: on Unix a program that left its process group on purpose
//! is only reached when a sandbox holds it, and on Windows only the program
//! itself is ended.

use std::io::Read;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_OUTPUT: usize = 128 * 1024 * 1024;
const MAX_ERRORS: usize = 1024 * 1024;

/// Says that what is under way is not wanted any more.
#[derive(Clone, Debug, Default)]
pub(crate) struct Halt(Arc<AtomicBool>);

impl Halt {
    pub(crate) fn already() -> Self {
        let halt = Self::default();
        halt.set();
        halt
    }

    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A sandbox ends with the thread that started it, not with the process, so
/// that thread has to stay for as long as the program is needed.
pub(crate) struct Running {
    pub(crate) child: Child,
    has_ended: bool,
}

impl Running {
    pub(crate) fn start(command: &mut Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
        }
        Ok(Self {
            child: command.spawn()?,
            has_ended: false,
        })
    }

    /// Without waiting for it: once it has been, its number may be another
    /// process's, and its group can no longer be ended safely.
    #[cfg(unix)]
    pub(crate) fn is_over(&mut self) -> bool {
        use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        if self.has_ended {
            return true;
        }
        !matches!(
            waitid(WaitId::Pid(Pid::from_child(&self.child)), options),
            Ok(None) | Err(rustix::io::Errno::INTR)
        )
    }

    #[cfg(not(unix))]
    pub(crate) fn is_over(&mut self) -> bool {
        self.has_ended || !matches!(self.child.try_wait(), Ok(None))
    }

    pub(crate) fn end(&mut self) -> Option<ExitStatus> {
        if !self.has_ended {
            self.has_ended = true;
            #[cfg(unix)]
            {
                use rustix::process::{Pid, Signal, kill_process_group};
                kill_process_group(Pid::from_child(&self.child), Signal::KILL).ok();
            }
            self.child.kill().ok();
        }
        self.child.wait().ok()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.end();
    }
}

/// Runs a program to its end, and no longer than `limit`.
pub(crate) fn run_to_end(
    name: &str,
    command: &mut Command,
    limit: Duration,
    halt: &Halt,
) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut running = Running::start(command)
        .map_err(|error| format!("{name} could not be started: {error}."))?;
    let output = read_all(running.child.stdout.take(), MAX_OUTPUT);
    let errors = read_all(running.child.stderr.take(), MAX_ERRORS);
    let deadline = Instant::now() + limit;
    while !running.is_over() {
        if halt.is_set() {
            return Err(format!("{name} was stopped."));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{name} was not done within {} seconds.",
                limit.as_secs_f32().ceil()
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = running
        .end()
        .ok_or_else(|| format!("{name} was lost sight of."))?;
    // What it started is ended too, so nothing holds the pipes open but a
    // program that got away.
    let grace = Duration::from_secs(5);
    let whole = |pipe: mpsc::Receiver<Option<Vec<u8>>>| {
        pipe.recv_timeout(grace)
            .map_err(|_| format!("{name} left something running."))?
            .ok_or_else(|| format!("{name} wrote more than can be read."))
    };
    Ok(Output {
        status,
        stdout: whole(output)?,
        stderr: whole(errors)?,
    })
}

/// `None` when there is more than `limit`, which is not read.
fn read_all(
    pipe: Option<impl Read + Send + 'static>,
    limit: usize,
) -> mpsc::Receiver<Option<Vec<u8>>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut read = Vec::new();
        if let Some(pipe) = pipe {
            pipe.take(limit as u64 + 1).read_to_end(&mut read).ok();
        }
        send.send((read.len() <= limit).then_some(read)).ok();
    });
    receive
}
