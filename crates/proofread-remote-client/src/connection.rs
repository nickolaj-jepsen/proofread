use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

/// Long enough for a large answer to something else, over the same slow link, to
/// come first.
const QUICK: Duration = Duration::from_secs(20);

const EXIT_GRACE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadlines {
    connect: Duration,
    call: Duration,
}

impl Deadlines {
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

enum Pending {
    Open(HashMap<RequestId, Reply>),
    Closed(String),
}

pub(crate) enum CallFailure {
    Lost(Problem),
    Failed(Problem),
    Cancelled,
}

impl CallFailure {
    pub(crate) fn into_problem(self) -> Problem {
        match self {
            Self::Lost(problem) | Self::Failed(problem) => problem,
            Self::Cancelled => Problem::new("Cancelled."),
        }
    }
}

enum Failure {
    Mismatch { problem: Problem, build: String },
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
    pub fn open(connector: &dyn Connector, alias: &Alias) -> Result<Self, Problem> {
        Self::open_within(connector, alias, Deadlines::default())
    }

    pub fn open_within(
        connector: &dyn Connector,
        alias: &Alias,
        deadlines: Deadlines,
    ) -> Result<Self, Problem> {
        Self::open_reporting(connector, alias, deadlines, &Setup::quiet())
    }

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

    pub fn alias(&self) -> &Alias {
        &self.alias
    }

    pub fn is_closed(&self) -> bool {
        matches!(*lock(&self.pending), Pending::Closed(_))
    }

    pub(crate) fn opened(&self) -> Instant {
        self.opened
    }

    pub fn call(&self, request: Request) -> Result<Answer, Problem> {
        self.exchange(request).map_err(CallFailure::into_problem)
    }

    pub(crate) fn exchange(&self, request: Request) -> Result<Answer, CallFailure> {
        let never = AtomicBool::new(false);
        self.exchange_cancellable(request, &never)
    }

    /// For what the helper answers at once. A host that hangs is noticed soon.
    pub(crate) fn exchange_quickly(&self, request: Request) -> Result<Answer, CallFailure> {
        let never = AtomicBool::new(false);
        self.exchange_within(request, &never, self.call_deadline.min(QUICK))
    }

    pub(crate) fn exchange_cancellable(
        &self,
        request: Request,
        cancel: &AtomicBool,
    ) -> Result<Answer, CallFailure> {
        self.exchange_within(request, cancel, self.call_deadline)
    }

    fn exchange_within(
        &self,
        request: Request,
        cancel: &AtomicBool,
        time: Duration,
    ) -> Result<Answer, CallFailure> {
        if cancel.load(Ordering::Relaxed) {
            return Err(CallFailure::Cancelled);
        }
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
            *lock(&self.pending) = Pending::Closed(reason.clone());
            return Err(CallFailure::Lost(Problem::new(reason)));
        }
        let deadline = Instant::now() + time;
        loop {
            if cancel.load(Ordering::Relaxed) {
                if let Pending::Open(waiting) = &mut *lock(&self.pending) {
                    waiting.remove(&id);
                }
                return Err(CallFailure::Cancelled);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if let Pending::Open(waiting) = &mut *lock(&self.pending) {
                    waiting.remove(&id);
                }
                return Err(CallFailure::Failed(Problem::new(format!(
                    "{} did not answer within {} seconds.",
                    self.alias,
                    time.as_secs_f32().ceil()
                ))));
            }
            let step = remaining.min(Duration::from_millis(50));
            match answer.recv_timeout(step) {
                Ok(answer) => return answer.map_err(CallFailure::Failed),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(CallFailure::Lost(Problem::new(
                        match &*lock(&self.pending) {
                            Pending::Closed(reason) => reason.clone(),
                            Pending::Open(_) => format!("Lost the connection to {}.", self.alias),
                        },
                    )));
                }
            }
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
