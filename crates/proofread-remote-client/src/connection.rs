//! One started helper: the handshake, then requests answered in any order.

use std::collections::HashMap;
use std::io::{BufReader, Write};
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use proofread_git::Problem;
use proofread_remote_protocol::{
    Answer, AnswerFrame, FrameError, FrameId, Hello, Request, RequestFrame, RequestId, read_frame,
    read_line, write_frame,
};

use crate::{Alias, Channel, Connector};

type Reply = mpsc::Sender<Result<Answer, Problem>>;

/// The requests waiting for an answer, or why none will come.
enum Pending {
    Open(HashMap<RequestId, Reply>),
    Closed(String),
}

/// A helper that has answered the handshake, and the requests in flight on it.
///
/// [`Self::call`] blocks the calling thread until its answer arrives; callers
/// on several threads share one connection. When the helper's output ends,
/// every waiting call fails at once with the reason.
pub struct Connection {
    alias: Alias,
    input: Mutex<Box<dyn Write + Send>>,
    pending: Arc<Mutex<Pending>>,
    next_id: AtomicU64,
    process: Mutex<Option<Child>>,
}

impl Connection {
    /// Start a helper for `alias` through `connector` and exchange hellos.
    pub fn open(connector: &dyn Connector, alias: &Alias) -> Result<Self, Problem> {
        let Channel {
            output,
            mut input,
            process,
            stderr,
        } = connector.connect(alias)?;
        let mut process = process;
        let explain = |reason: String| {
            let said = stderr
                .as_ref()
                .map(|kept| {
                    kept.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .trim()
                        .to_owned()
                })
                .unwrap_or_default();
            let reason = if said.is_empty() {
                reason
            } else {
                format!("{reason} {said}")
            };
            Problem::new(format!("Can't reach {alias}: {reason}"))
        };
        let mut output = BufReader::new(output);
        // The hello goes first both ways; a helper that refuses this build
        // still sends its own, so the problem can name both.
        let sent = write_frame(&mut input, &Hello::current());
        let hello = match read_frame::<Hello>(&mut output) {
            Ok(Some(hello)) => hello,
            failed => {
                stop(&mut process);
                let reason = match failed {
                    Err(error) => format!("the helper did not start: {error}."),
                    _ => "the helper did not start.".to_owned(),
                };
                return Err(explain(reason));
            }
        };
        if let Err(mismatch) = hello.check() {
            stop(&mut process);
            return Err(Problem::new(format!(
                "The helper on {alias} is another version. {mismatch}"
            )));
        }
        if let Err(error) = sent {
            stop(&mut process);
            return Err(explain(format!(
                "the helper could not be written to: {error}."
            )));
        }
        let pending = Arc::new(Mutex::new(Pending::Open(HashMap::new())));
        let reading = Arc::clone(&pending);
        let host = alias.clone();
        std::thread::spawn(move || {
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
        });
        Ok(Self {
            alias: alias.clone(),
            input: Mutex::new(input),
            pending,
            next_id: AtomicU64::new(1),
            process: Mutex::new(process),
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

    /// Send `request` and wait for its answer.
    pub fn call(&self, request: Request) -> Result<Answer, Problem> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = mpsc::channel();
        match &mut *lock(&self.pending) {
            Pending::Open(waiting) => {
                waiting.insert(id, reply);
            }
            Pending::Closed(reason) => return Err(Problem::new(reason.clone())),
        }
        let sent = {
            let mut input = self
                .input
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            write_frame(&mut *input, &RequestFrame { id, request })
        };
        if let Err(error) = sent {
            if let Pending::Open(waiting) = &mut *lock(&self.pending) {
                waiting.remove(&id);
            }
            return Err(Problem::new(format!(
                "Lost the connection to {}: {error}.",
                self.alias
            )));
        }
        answer.recv().unwrap_or_else(|_| {
            Err(Problem::new(match &*lock(&self.pending) {
                Pending::Closed(reason) => reason.clone(),
                Pending::Open(_) => format!("Lost the connection to {}.", self.alias),
            }))
        })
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
        stop(
            self.process
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
    }
}

fn stop(process: &mut Option<Child>) {
    if let Some(mut child) = process.take() {
        child.kill().ok();
        child.wait().ok();
    }
}

fn lock(pending: &Mutex<Pending>) -> std::sync::MutexGuard<'_, Pending> {
    pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
