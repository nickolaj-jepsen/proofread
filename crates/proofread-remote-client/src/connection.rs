//! One started helper: the handshake, then requests answered in any order.

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proofread_git::Problem;
use proofread_remote_protocol::{
    Answer, AnswerFrame, FrameError, FrameId, Hello, Request, RequestFrame, RequestId, read_frame,
    read_line, write_frame,
};

use crate::connector::ErrorOutput;
use crate::{Alias, Channel, Connector, Setup};

type Reply = mpsc::Sender<Result<Answer, Problem>>;

/// How long a helper has after its output ends to exit and finish its error
/// output, before what it said is read without the rest.
const EXIT_GRACE: Duration = Duration::from_millis(500);

/// How long a connection waits: for the helper's hello, and for each answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadlines {
    connect: Duration,
    call: Duration,
}

impl Deadlines {
    /// Wait `connect` for the helper to start and greet, and `call` for each
    /// answer.
    pub fn new(connect: Duration, call: Duration) -> Self {
        Self { connect, call }
    }
}

impl Default for Deadlines {
    /// Half a minute to connect, past ssh's own `ConnectTimeout`, and two
    /// minutes for an answer: a large branch comparison over a slow link still
    /// arrives, and a helper that hangs is given up on.
    fn default() -> Self {
        Self::new(Duration::from_secs(30), Duration::from_secs(120))
    }
}

/// The requests waiting for an answer, or why none will come.
enum Pending {
    Open(HashMap<RequestId, Reply>),
    Closed(String),
}

/// Why a call has no answer.
pub(crate) enum CallFailure {
    /// The connection ended before the answer came: the request may be asked
    /// again on a new one.
    Lost(Problem),
    /// The helper answered with something unreadable, or not in time.
    Failed(Problem),
}

impl CallFailure {
    pub(crate) fn into_problem(self) -> Problem {
        match self {
            Self::Lost(problem) | Self::Failed(problem) => problem,
        }
    }
}

/// Why one attempt to open a connection failed.
enum Failure {
    /// The helper file started is not the build its name says.
    Mismatch {
        problem: Problem,
        build: String,
    },
    Other(Problem),
}

impl Failure {
    fn into_problem(self) -> Problem {
        match self {
            Self::Mismatch { problem, .. } | Self::Other(problem) => problem,
        }
    }
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self::Other(problem)
    }
}

/// A helper that has answered the handshake, and the requests in flight on it.
///
/// [`Self::call`] blocks the calling thread until its answer arrives or its
/// deadline passes; callers on several threads share one connection. When the
/// helper's output ends, every waiting call fails at once with the reason, and
/// the helper's process is reaped.
pub struct Connection {
    alias: Alias,
    input: Mutex<Box<dyn Write + Send>>,
    pending: Arc<Mutex<Pending>>,
    next_id: AtomicU64,
    process: Arc<Mutex<Option<Child>>>,
    call_deadline: Duration,
    opened: Instant,
}

impl Connection {
    /// Start a helper for `alias` through `connector` and exchange hellos,
    /// with the default [`Deadlines`].
    pub fn open(connector: &dyn Connector, alias: &Alias) -> Result<Self, Problem> {
        Self::open_within(connector, alias, Deadlines::default())
    }

    /// Start a helper for `alias` through `connector` and exchange hellos
    /// within `deadlines`.
    pub fn open_within(
        connector: &dyn Connector,
        alias: &Alias,
        deadlines: Deadlines,
    ) -> Result<Self, Problem> {
        Self::open_reporting(connector, alias, deadlines, &Setup::quiet())
    }

    /// [`Self::open_within`], telling `setup` when the host is set up first.
    ///
    /// A helper installed under the build the app expects whose hello names
    /// another is discarded through the connector and installed afresh, once;
    /// a second mismatch is the error.
    pub fn open_reporting(
        connector: &dyn Connector,
        alias: &Alias,
        deadlines: Deadlines,
        setup: &Setup<'_>,
    ) -> Result<Self, Problem> {
        match Self::open_once(connector, alias, deadlines, setup) {
            Err(Failure::Mismatch { problem, build }) => {
                if connector.discard(alias, &build) {
                    Self::open_once(connector, alias, deadlines, setup)
                        .map_err(|failure| failure.into_problem())
                } else {
                    Err(problem)
                }
            }
            other => other.map_err(Failure::into_problem),
        }
    }

    fn open_once(
        connector: &dyn Connector,
        alias: &Alias,
        deadlines: Deadlines,
        setup: &Setup<'_>,
    ) -> Result<Self, Failure> {
        let Channel {
            output,
            mut input,
            process,
            stderr,
            build,
        } = connector.connect_reporting(alias, setup)?;
        let ours = build.as_deref().map_or_else(Hello::current, Hello::new);
        let process = Arc::new(Mutex::new(process));
        let pending = Arc::new(Mutex::new(Pending::Open(HashMap::new())));
        let (greeted, greeting) = mpsc::channel();
        read_answers(
            alias.clone(),
            output,
            greeted,
            Arc::clone(&pending),
            Arc::clone(&process),
        );
        // The hello goes first both ways; a helper that refuses this build
        // still sends its own, so the problem can name both.
        let sent = write_frame(&mut input, &ours);
        let hello = match greeting.recv_timeout(deadlines.connect) {
            Ok(Ok(Some(hello))) => hello,
            Ok(Ok(None)) => {
                return Err(explain(
                    alias,
                    &process,
                    stderr,
                    "the helper did not start.".to_owned(),
                )
                .into());
            }
            Ok(Err(error)) => {
                return Err(explain(
                    alias,
                    &process,
                    stderr,
                    format!("the helper did not start: {error}."),
                )
                .into());
            }
            Err(_) => {
                stop(&process);
                return Err(Problem::new(format!(
                    "Can't reach {alias}: no answer within {} seconds.",
                    deadlines.connect.as_secs_f32().ceil()
                ))
                .into());
            }
        };
        if let Err(mismatch) = hello.check(&ours) {
            stop(&process);
            let problem = Problem::new(format!(
                "The helper on {alias} is another version. {mismatch}"
            ));
            return Err(match build {
                Some(build) => Failure::Mismatch { problem, build },
                None => Failure::Other(problem),
            });
        }
        if let Err(error) = sent {
            return Err(explain(
                alias,
                &process,
                stderr,
                format!("the helper could not be written to: {error}."),
            )
            .into());
        }
        Ok(Self {
            alias: alias.clone(),
            input: Mutex::new(input),
            pending,
            next_id: AtomicU64::new(1),
            process,
            call_deadline: deadlines.call,
            opened: Instant::now(),
        })
    }

    /// The host this connection reaches.
    pub fn alias(&self) -> &Alias {
        &self.alias
    }

    /// Whether the helper's output has ended: no call on it can be answered.
    pub fn is_closed(&self) -> bool {
        matches!(*lock(&self.pending), Pending::Closed(_))
    }

    /// When the handshake finished.
    pub(crate) fn opened(&self) -> Instant {
        self.opened
    }

    /// Send `request` and wait for its answer.
    pub fn call(&self, request: Request) -> Result<Answer, Problem> {
        self.exchange(request).map_err(CallFailure::into_problem)
    }

    /// Send `request` and wait for its answer, saying whether a failure lost
    /// the connection.
    pub(crate) fn exchange(&self, request: Request) -> Result<Answer, CallFailure> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = mpsc::channel();
        match &mut *lock(&self.pending) {
            Pending::Open(waiting) => {
                waiting.insert(id, reply);
            }
            Pending::Closed(reason) => {
                return Err(CallFailure::Lost(Problem::new(reason.clone())));
            }
        }
        let sent = {
            let mut input = self
                .input
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            write_frame(&mut *input, &RequestFrame { id, request })
        };
        if let Err(error) = sent {
            let reason = format!("Lost the connection to {}: {error}.", self.alias);
            // Nothing more can be sent, so no call waits on this connection.
            *lock(&self.pending) = Pending::Closed(reason.clone());
            return Err(CallFailure::Lost(Problem::new(reason)));
        }
        match answer.recv_timeout(self.call_deadline) {
            Ok(answer) => answer.map_err(CallFailure::Failed),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Pending::Open(waiting) = &mut *lock(&self.pending) {
                    waiting.remove(&id);
                }
                Err(CallFailure::Failed(Problem::new(format!(
                    "{} did not answer within {} seconds.",
                    self.alias,
                    self.call_deadline.as_secs_f32().ceil()
                ))))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(CallFailure::Lost(Problem::new(
                match &*lock(&self.pending) {
                    Pending::Closed(reason) => reason.clone(),
                    Pending::Open(_) => format!("Lost the connection to {}.", self.alias),
                },
            ))),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // The helper exits when its input closes; the process is stopped too,
        // so nothing is left running whatever state it is in.
        let input = std::mem::replace(
            self.input
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            Box::new(std::io::sink()),
        );
        drop(input);
        stop(&self.process);
    }
}

/// Read the helper's hello, handing it to `greeted`, then its answers, each
/// to the call waiting for it. When the output ends every waiting call fails
/// with the reason, and the helper's process is reaped.
fn read_answers(
    host: Alias,
    output: Box<dyn Read + Send>,
    greeted: mpsc::Sender<Result<Option<Hello>, FrameError>>,
    reading: Arc<Mutex<Pending>>,
    process: Arc<Mutex<Option<Child>>>,
) {
    std::thread::spawn(move || {
        let mut output = BufReader::new(output);
        let hello = read_frame::<Hello>(&mut output);
        let greeted_well = matches!(hello, Ok(Some(_)));
        greeted.send(hello).ok();
        if !greeted_well {
            // The opener explains the failure from the process's exit and
            // error output, and stops it.
            return;
        }
        let reason = loop {
            let line = match read_line(&mut output) {
                Ok(Some(line)) => line,
                Ok(None) => break "the connection closed.".to_owned(),
                Err(error) => break format!("{error}."),
            };
            let (id, answer) = match serde_json::from_slice::<AnswerFrame>(&line) {
                Ok(AnswerFrame { id, answer }) => (id, Ok(answer)),
                Err(error) => match serde_json::from_slice::<FrameId>(&line) {
                    Ok(FrameId { id }) => (
                        id,
                        Err(Problem::new(format!(
                            "The answer from {host} could not be read: {}",
                            FrameError::Malformed(error)
                        ))),
                    ),
                    Err(_) => break FrameError::Malformed(error).to_string(),
                },
            };
            let reply = match &mut *lock(&reading) {
                Pending::Open(waiting) => waiting.remove(&id),
                Pending::Closed(_) => None,
            };
            if let Some(reply) = reply {
                reply.send(answer).ok();
            }
        };
        // Dropping every waiting reply wakes its caller with the reason.
        *lock(&reading) = Pending::Closed(format!("Lost the connection to {host}: {reason}"));
        drop(output);
        stop(&process);
    });
}

/// The problem for a helper that ended before its hello: from what ssh said
/// and how it exited, when it ran in a process. The process is stopped.
fn explain(
    alias: &Alias,
    process: &Mutex<Option<Child>>,
    stderr: Option<ErrorOutput>,
    reason: String,
) -> Problem {
    let status = exit_within(process, EXIT_GRACE);
    stop(process);
    let said = stderr
        .map(|stderr| stderr.read_within(EXIT_GRACE))
        .unwrap_or_default();
    classify(alias, status, said.trim(), &reason)
}

/// Which of the plain failures a helper that did not start is.
fn classify(alias: &Alias, status: Option<ExitStatus>, said: &str, reason: &str) -> Problem {
    let lower = said.to_ascii_lowercase();
    let confirmation = [
        "permission denied",
        "host key verification failed",
        "remote host identification has changed",
        "no more authentication methods",
        "passphrase",
        "password",
    ];
    if confirmation.iter().any(|sign| lower.contains(sign)) {
        return Problem::new(format!(
            "{alias} needs a password or confirmation: connect once with `ssh {alias}` in a \
             terminal, then Retry."
        ));
    }
    // A shell exits 127 for a command it cannot find, 126 for one it cannot
    // run; ssh's own failures exit 255.
    if matches!(status.and_then(|status| status.code()), Some(126 | 127)) {
        let said = if said.is_empty() {
            String::new()
        } else {
            format!(" {said}")
        };
        return Problem::new(format!("Proofread's helper is missing on {alias}.{said}"));
    }
    if said.is_empty() {
        Problem::new(format!("Can't reach {alias}: {reason}"))
    } else {
        Problem::new(format!("Can't reach {alias}: {said}"))
    }
}

/// How the process exited, when it does within `grace`.
fn exit_within(process: &Mutex<Option<Child>>, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        {
            let mut process = process
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match process.as_mut().map(Child::try_wait) {
                None | Some(Err(_)) => return None,
                Some(Ok(Some(status))) => return Some(status),
                Some(Ok(None)) => {}
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Stop the helper's process, if it runs in one, and reap it.
fn stop(process: &Mutex<Option<Child>>) {
    let child = process
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(mut child) = child {
        child.kill().ok();
        child.wait().ok();
    }
}

fn lock(pending: &Mutex<Pending>) -> std::sync::MutexGuard<'_, Pending> {
    pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
