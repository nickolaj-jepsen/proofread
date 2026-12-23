//! One language server, spoken to over its input and output.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::process::{Halt, Running};
use crate::servers::Readiness;
use crate::{Stage, uri};

const MAX_MESSAGE: usize = 128 * 1024 * 1024;
const MAX_HEADER: u64 = 4 * 1024;
const MAX_HEADERS: usize = 32;
/// What may wait for a server that does not read what it is told.
const MAX_UNSENT: usize = 256 * 1024 * 1024;
const ERROR_LINES: usize = 4;
const MAX_ERROR_LINE: usize = 300;

const CONTENT_MODIFIED: i64 = -32801;
const SERVER_CANCELLED: i64 = -32802;
const METHOD_NOT_FOUND: i64 = -32601;

/// The title under which gopls tells for as long as it lasts that it could not
/// load some of the code. It is no work that ends.
const LOAD_FAILURE: &str = "Error loading workspace";

const STEP: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Patience {
    /// For the server to read the whole tree.
    pub(crate) indexing: Duration,
    /// For one answer after that.
    pub(crate) request: Duration,
    /// How long it has to say nothing new before it is taken to be ready: one
    /// piece of work ends a moment before the next begins.
    pub(crate) quiet: Duration,
    /// For a server that says when it is busy to say so at all.
    pub(crate) first_sign: Duration,
    /// How long it has to say that something is wrong before it is believed.
    pub(crate) trouble: Duration,
    /// For it to end by itself when it is asked to.
    pub(crate) goodbye: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            indexing: Duration::from_mins(5),
            request: Duration::from_mins(1),
            quiet: Duration::from_millis(300),
            first_sign: Duration::from_secs(20),
            trouble: Duration::from_secs(10),
            goodbye: Duration::from_secs(1),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// Nobody waits for it any more.
    Halted,
    /// The server is of no more use.
    Over(String),
    /// Only this could not be answered.
    Refused(String),
}

/// A server that is ready, or that never said whether it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ready {
    Yes,
    Unsaid,
}

pub(crate) struct Start<'a> {
    pub(crate) name: String,
    pub(crate) command: Command,
    pub(crate) tree: &'a Path,
    pub(crate) initialization: Value,
    pub(crate) settings: BTreeMap<String, Value>,
    pub(crate) readiness: Readiness,
    pub(crate) patience: Patience,
    pub(crate) halt: Halt,
}

pub(crate) struct Client {
    name: String,
    wire: Arc<Wire>,
    process: Mutex<Running>,
    readiness: Readiness,
    patience: Patience,
    halt: Halt,
    started: Instant,
    has_answered: AtomicBool,
    opened: Mutex<HashSet<String>>,
    counts_bytes: bool,
}

struct Wire {
    heard: Mutex<Heard>,
    changed: Condvar,
    outgoing: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    unsent: AtomicUsize,
    settings: BTreeMap<String, Value>,
    tree: String,
}

struct Heard {
    next_id: u64,
    /// The requests that are under way, with the reply once there is one.
    replies: HashMap<u64, Option<Result<Value, Refusal>>>,
    closed: Option<String>,
    output_ended: bool,
    errors: VecDeque<String>,
    errors_ended: bool,
    status: Option<Status>,
    /// The work that has begun and not ended.
    work: HashSet<String>,
    has_worked: bool,
    /// With the token it was told under.
    load_failure: Option<(String, String)>,
    percent: Option<u8>,
    changed: Instant,
}

struct Status {
    is_quiescent: bool,
    is_in_trouble: bool,
    message: String,
}

struct Refusal {
    code: i64,
    message: String,
}

impl Client {
    /// Starts it and greets it. It has read nothing yet then.
    pub(crate) fn start(start: Start<'_>) -> Result<Self, Trouble> {
        let Start {
            name,
            mut command,
            tree,
            initialization,
            settings,
            readiness,
            patience,
            halt,
        } = start;
        let tree =
            uri::of_path(tree).ok_or_else(|| Trouble::Over("The copy has no address.".into()))?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut process = Running::start(&mut command)
            .map_err(|error| Trouble::Over(format!("{name} could not be started: {error}.")))?;
        let (outgoing, unsent) = mpsc::channel();
        let wire = Arc::new(Wire {
            heard: Mutex::new(Heard {
                next_id: 1,
                replies: HashMap::new(),
                closed: None,
                output_ended: false,
                errors: VecDeque::new(),
                errors_ended: false,
                status: None,
                work: HashSet::new(),
                has_worked: false,
                load_failure: None,
                percent: None,
                changed: Instant::now(),
            }),
            changed: Condvar::new(),
            outgoing: Mutex::new(Some(outgoing)),
            unsent: AtomicUsize::new(0),
            settings,
            tree: tree.clone(),
        });
        // Each pipe has a thread of its own, so that none can fill up while
        // another is waited for.
        if let Some(input) = process.child.stdin.take() {
            let wire = Arc::clone(&wire);
            std::thread::spawn(move || wire.write_all(input, &unsent));
        }
        if let Some(output) = process.child.stdout.take() {
            let wire = Arc::clone(&wire);
            std::thread::spawn(move || wire.read_all(output));
        }
        if let Some(errors) = process.child.stderr.take() {
            let wire = Arc::clone(&wire);
            std::thread::spawn(move || wire.read_errors(errors));
        }
        let mut client = Self {
            name,
            wire,
            process: Mutex::new(process),
            readiness,
            patience,
            halt,
            started: Instant::now(),
            has_answered: AtomicBool::new(false),
            opened: Mutex::default(),
            counts_bytes: false,
        };
        let greeting = client.request_within(
            "initialize",
            greeting(&tree, initialization),
            patience.indexing,
        )?;
        client.counts_bytes = match greeting["capabilities"]["positionEncoding"].as_str() {
            Some("utf-8") => true,
            None | Some("utf-16") => false,
            Some(other) => {
                return Err(Trouble::Over(format!(
                    "{} counts characters as {}, which was not offered.",
                    client.name,
                    clean(other)
                )));
            }
        };
        client.notify("initialized", json!({}));
        client.wire.heard().changed = Instant::now();
        Ok(client)
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the places it names are counted in bytes, and not in UTF-16.
    pub(crate) fn counts_bytes(&self) -> bool {
        self.counts_bytes
    }

    /// What it could not load, in a sentence.
    pub(crate) fn load_failure(&self) -> Option<String> {
        let heard = self.wire.heard();
        let (_, why) = heard.load_failure.as_ref()?;
        Some(format!(
            "{} could not load all of the code: {why}",
            self.name
        ))
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.notice_an_end();
        self.wire.heard().closed.is_some()
    }

    fn process(&self) -> MutexGuard<'_, Running> {
        self.process.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something it started may hold its output open after it is gone.
    fn notice_an_end(&self) {
        let mut process = self.process();
        if process.is_over() {
            process.end();
            let deadline = Instant::now() + Duration::from_millis(500);
            drop(self.wire.wait_for(deadline, |heard| heard.closed.is_some()));
            self.wire.close("it ended".to_owned());
        }
    }

    pub(crate) fn stage(&self) -> Stage {
        let heard = self.wire.heard();
        let is_reading = match self.readiness {
            Readiness::Answers => !heard.work.is_empty(),
            _ => !matches!(self.readiness_of(&heard), Some(Ok(_))),
        };
        if is_reading {
            Stage::Indexing(heard.percent)
        } else {
            Stage::Asking
        }
    }

    fn has_answered(&self) -> bool {
        self.has_answered.load(Ordering::Relaxed)
    }

    /// Says what a file holds, once: some servers know nothing of a file that
    /// was not opened.
    pub(crate) fn open(&self, uri: &str, language: &str, text: &str) {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        if opened.insert(uri.to_owned()) {
            // While it is locked: whoever finds it opened asks about it next.
            self.notify(
                "textDocument/didOpen",
                json!({ "textDocument": {
                    "uri": uri, "languageId": language, "version": 1, "text": text
                } }),
            );
        }
    }

    pub(crate) fn has_opened(&self, uri: &str) -> bool {
        self.opened
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(uri)
    }

    /// Waits until it has read the whole tree. Until then it leaves things out
    /// without saying so.
    pub(crate) fn wait_until_ready(&self) -> Result<Ready, Trouble> {
        let deadline = Instant::now() + self.patience.indexing;
        self.wait(deadline, &self.halt, |heard| self.readiness_of(heard))?
            .unwrap_or_else(|| {
                Err(Trouble::Over(format!(
                    "{} did not finish reading the code within {}.",
                    self.name,
                    spoken(self.patience.indexing)
                )))
            })
    }

    /// `None` while it is not.
    fn readiness_of(&self, heard: &Heard) -> Option<Result<Ready, Trouble>> {
        let is_quiet = heard.changed.elapsed() >= self.patience.quiet;
        match self.readiness {
            Readiness::Answers => Some(Ok(Ready::Yes)),
            Readiness::ServerStatus => {
                let status = heard.status.as_ref().filter(|status| status.is_quiescent)?;
                if !status.is_in_trouble {
                    return is_quiet.then_some(Ok(Ready::Yes));
                }
                (heard.changed.elapsed() >= self.patience.trouble).then(|| {
                    Err(Trouble::Over(format!(
                        "{} could not read the code: {}",
                        self.name, status.message
                    )))
                })
            }
            Readiness::Progress if heard.has_worked => {
                (heard.work.is_empty() && is_quiet).then_some(Ok(Ready::Yes))
            }
            Readiness::Progress => {
                (self.started.elapsed() >= self.patience.first_sign).then_some(Ok(Ready::Unsaid))
            }
        }
    }

    pub(crate) fn request(&self, method: &str, params: Value) -> Result<Value, Trouble> {
        // One that holds answers back does all its reading before the first.
        let within = if self.readiness == Readiness::Answers && !self.has_answered() {
            self.patience.indexing
        } else {
            self.patience.request
        };
        let answer = self.request_within(method, params, within)?;
        self.has_answered.store(true, Ordering::Relaxed);
        Ok(answer)
    }

    fn request_within(
        &self,
        method: &str,
        params: Value,
        within: Duration,
    ) -> Result<Value, Trouble> {
        let deadline = Instant::now() + within;
        let mut pause = STEP;
        loop {
            let late = || {
                Trouble::Over(format!(
                    "{} did not answer within {}.",
                    self.name,
                    spoken(within)
                ))
            };
            let refusal = match self.exchange(method, &params, deadline, &self.halt)? {
                Some(Ok(answer)) => return Ok(answer),
                Some(Err(refusal)) => refusal,
                None => return Err(late()),
            };
            if !matches!(refusal.code, CONTENT_MODIFIED | SERVER_CANCELLED) {
                return Err(Trouble::Refused(format!(
                    "{} could not answer: {}",
                    self.name, refusal.message
                )));
            }
            let until = Instant::now() + pause;
            if until >= deadline {
                return Err(late());
            }
            self.wait(until, &self.halt, |_| None::<()>)?;
            pause = (pause * 2).min(Duration::from_secs(1));
        }
    }

    /// `None` when there was no reply in time.
    fn exchange(
        &self,
        method: &str,
        params: &Value,
        deadline: Instant,
        halt: &Halt,
    ) -> Result<Option<Result<Value, Refusal>>, Trouble> {
        let id = {
            let mut heard = self.wire.heard();
            let id = heard.next_id;
            heard.next_id += 1;
            heard.replies.insert(id, None);
            id
        };
        let mut message = json!({ "id": id, "method": method });
        if !params.is_null() {
            message["params"] = params.clone();
        }
        self.wire.send(message);
        let reply = self.wait(deadline, halt, |heard| {
            heard.replies.get_mut(&id).and_then(Option::take)
        });
        self.wire.heard().replies.remove(&id);
        if !matches!(reply, Ok(Some(_))) {
            self.notify("$/cancelRequest", json!({ "id": id }));
        }
        reply
    }

    fn notify(&self, method: &str, params: Value) {
        self.wire
            .send(json!({ "method": method, "params": params }));
    }

    /// `None` when `deadline` comes first.
    fn wait<T>(
        &self,
        deadline: Instant,
        halt: &Halt,
        mut check: impl FnMut(&mut Heard) -> Option<T>,
    ) -> Result<Option<T>, Trouble> {
        let mut heard = self.wire.heard();
        loop {
            if halt.is_set() {
                return Err(Trouble::Halted);
            }
            if let Some(found) = check(&mut heard) {
                return Ok(Some(found));
            }
            if heard.closed.is_some() {
                drop(heard);
                return Err(self.why_it_closed());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let (woken, waited) = self
                .wire
                .changed
                .wait_timeout(heard, left.min(STEP))
                .unwrap_or_else(PoisonError::into_inner);
            heard = woken;
            if waited.timed_out() && heard.closed.is_none() {
                drop(heard);
                self.notice_an_end();
                heard = self.wire.heard();
            }
        }
    }

    /// With the last it said about itself, which takes a moment to arrive.
    fn why_it_closed(&self) -> Trouble {
        let deadline = Instant::now() + Duration::from_millis(500);
        let heard = self.wire.wait_for(deadline, |heard| heard.errors_ended);
        let reason = heard.closed.as_deref().unwrap_or("it ended");
        let mut why = format!("{} stopped: {reason}.", self.name);
        if !heard.errors.is_empty() {
            let said: Vec<_> = heard.errors.iter().map(String::as_str).collect();
            why.push_str(" It said: ");
            why.push_str(&said.join(" "));
        }
        Trouble::Over(why)
    }

    /// Ends it with all it started, after asking it to unless there is a hurry.
    pub(crate) fn end(&self, hurry: &Halt) {
        if !hurry.is_set() && !self.is_closed() {
            let deadline = Instant::now() + self.patience.goodbye;
            if let Ok(Some(_)) = self.exchange("shutdown", &Value::Null, deadline, hurry) {
                self.wire.send(json!({ "method": "exit" }));
                self.wire.hang_up();
                // Not until its output ends: what it started may hold that open.
                while !hurry.is_set() && Instant::now() < deadline && !self.process().is_over() {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
        self.wire.hang_up();
        self.process().end();
        // What it started inside a sandbox ends a moment later, and until then
        // still uses the files.
        let deadline = Instant::now() + Duration::from_secs(2);
        drop(self.wire.wait_for(deadline, |heard| heard.output_ended));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.end(&Halt::already());
    }
}

impl Wire {
    fn heard(&self) -> MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_for(&self, deadline: Instant, check: impl Fn(&Heard) -> bool) -> MutexGuard<'_, Heard> {
        let left = deadline.saturating_duration_since(Instant::now());
        self.changed
            .wait_timeout_while(self.heard(), left, |heard| !check(heard))
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    fn close(&self, reason: String) {
        self.heard().closed.get_or_insert(reason);
        self.changed.notify_all();
        self.hang_up();
    }

    fn hang_up(&self) {
        self.outgoing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// Never waits for the server to read it.
    fn send(&self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        let content = message.to_string();
        let framed = format!("Content-Length: {}\r\n\r\n{content}", content.len()).into_bytes();
        let unsent = self.unsent.fetch_add(framed.len(), Ordering::Relaxed) + framed.len();
        if unsent > MAX_UNSENT {
            self.close("it does not read what it is asked".to_owned());
            return;
        }
        if let Some(outgoing) = &*self.outgoing.lock().unwrap_or_else(PoisonError::into_inner) {
            outgoing.send(framed).ok();
        }
    }

    fn write_all(&self, mut input: impl Write, messages: &mpsc::Receiver<Vec<u8>>) {
        for message in messages {
            // Its output says why it is gone, so this does not.
            if input
                .write_all(&message)
                .and_then(|()| input.flush())
                .is_err()
            {
                break;
            }
            self.unsent.fetch_sub(message.len(), Ordering::Relaxed);
        }
    }

    fn read_all(&self, output: impl Read) {
        let mut output = BufReader::new(output);
        let reason = loop {
            match read_message(&mut output) {
                Ok(Some(message)) => self.hear(message),
                Ok(None) => break "it ended".to_owned(),
                Err(reason) => break reason,
            }
        };
        self.close(reason);
        // One that talks nonsense may go on until it is ended.
        std::io::copy(&mut output, &mut std::io::sink()).ok();
        self.heard().output_ended = true;
        self.changed.notify_all();
    }

    fn read_errors(&self, errors: impl Read) {
        let mut errors = BufReader::new(errors);
        let mut line = Vec::new();
        loop {
            line.clear();
            let limit = 64 * 1024;
            match errors.by_ref().take(limit).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let said = clean(&String::from_utf8_lossy(&line));
            if !said.is_empty() {
                let mut heard = self.heard();
                heard.errors.push_back(said);
                if heard.errors.len() > ERROR_LINES {
                    heard.errors.pop_front();
                }
            }
        }
        self.heard().errors_ended = true;
        self.changed.notify_all();
    }

    fn hear(&self, mut message: Value) {
        let id = message.get("id").filter(|id| !id.is_null()).cloned();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match (method, id) {
            (Some(method), Some(id)) => {
                let answer = self.answer(&method, &message["params"]);
                self.send(match answer {
                    Ok(result) => json!({ "id": id, "result": result }),
                    Err(error) => json!({ "id": id, "error": error }),
                });
            }
            (Some(method), None) => {
                self.heard().note(&method, &message["params"]);
                self.changed.notify_all();
            }
            (None, Some(id)) => {
                let reply = match message.get_mut("error").map(Value::take) {
                    Some(error) if !error.is_null() => Err(Refusal {
                        code: error["code"].as_i64().unwrap_or_default(),
                        message: clean(error["message"].as_str().unwrap_or("it did not say why")),
                    }),
                    _ => Ok(message["result"].take()),
                };
                if let Some(id) = id.as_u64()
                    && let Some(waiting) = self.heard().replies.get_mut(&id)
                {
                    *waiting = Some(reply);
                }
                self.changed.notify_all();
            }
            (None, None) => {}
        }
    }

    fn answer(&self, method: &str, params: &Value) -> Result<Value, Value> {
        match method {
            "workspace/configuration" => {
                let items = params["items"].as_array().map_or(&[][..], Vec::as_slice);
                Ok(items
                    .iter()
                    .map(|item| setting(&self.settings, item["section"].as_str().unwrap_or("")))
                    .collect())
            }
            "workspace/workspaceFolders" => Ok(folders(&self.tree)),
            "workspace/applyEdit" => Ok(json!({ "applied": false })),
            "window/showDocument" => Ok(json!({ "success": false })),
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest" => Ok(Value::Null),
            _ if method.starts_with("workspace/") && method.ends_with("/refresh") => {
                Ok(Value::Null)
            }
            _ => Err(json!({ "code": METHOD_NOT_FOUND, "message": "Not supported." })),
        }
    }
}

impl Heard {
    fn note(&mut self, method: &str, params: &Value) {
        match method {
            "experimental/serverStatus" => {
                let status = Status {
                    is_quiescent: params["quiescent"].as_bool().unwrap_or(false),
                    is_in_trouble: params["health"].as_str() == Some("error"),
                    message: clean(params["message"].as_str().unwrap_or("it did not say why.")),
                };
                let is_new = self.status.as_ref().is_none_or(|old| {
                    (old.is_quiescent, old.is_in_trouble)
                        != (status.is_quiescent, status.is_in_trouble)
                });
                if is_new {
                    self.changed = Instant::now();
                }
                self.status = Some(status);
            }
            "$/progress" => {
                let token = params["token"].to_string();
                let value = &params["value"];
                if value["title"] == LOAD_FAILURE {
                    let why = clean(value["message"].as_str().unwrap_or("it did not say why."));
                    self.load_failure = Some((token, why));
                    self.has_worked = true;
                    self.changed = Instant::now();
                    return;
                }
                if let Some((failed, why)) = &mut self.load_failure
                    && *failed == token
                {
                    if value["kind"] == "end" {
                        self.load_failure = None;
                        self.changed = Instant::now();
                    } else if let Some(message) = value["message"].as_str() {
                        *why = clean(message);
                    }
                    return;
                }
                match value["kind"].as_str() {
                    Some("begin") => {
                        self.work.insert(token);
                        self.has_worked = true;
                        self.changed = Instant::now();
                    }
                    Some("end") if self.work.remove(&token) => self.changed = Instant::now(),
                    Some("report") if self.work.contains(&token) => {}
                    _ => return,
                }
                if self.work.is_empty() {
                    self.percent = None;
                } else if let Some(percent) = value["percentage"].as_f64() {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let percent = percent.clamp(0.0, 100.0) as u8;
                    self.percent = Some(percent);
                }
            }
            _ => {}
        }
    }
}

/// `None` at the end of the output.
fn read_message(output: &mut impl BufRead) -> Result<Option<Value>, String> {
    let failed = |error: std::io::Error| format!("its output could not be read: {error}");
    let nonsense = || "what it wrote is not the language server protocol".to_owned();
    let mut length = None;
    for read in 0..=MAX_HEADERS {
        let mut line = Vec::new();
        output
            .by_ref()
            .take(MAX_HEADER)
            .read_until(b'\n', &mut line)
            .map_err(failed)?;
        if line.is_empty() && read == 0 {
            return Ok(None);
        }
        let line = line.strip_suffix(b"\n").ok_or_else(nonsense)?;
        let line = std::str::from_utf8(line.strip_suffix(b"\r").unwrap_or(line))
            .map_err(|_| nonsense())?;
        if line.is_empty() {
            let length: usize = length.ok_or_else(nonsense)?;
            if length > MAX_MESSAGE {
                return Err("it sent more at once than can be read".to_owned());
            }
            let mut content = Vec::new();
            output
                .by_ref()
                .take(length as u64)
                .read_to_end(&mut content)
                .map_err(failed)?;
            if content.len() < length {
                return Err("it ended in the middle of a message".to_owned());
            }
            return serde_json::from_slice(&content)
                .map(Some)
                .map_err(|_| nonsense());
        }
        let (name, value) = line.split_once(':').ok_or_else(nonsense)?;
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse().map_err(|_| nonsense())?);
        }
    }
    Err(nonsense())
}

fn greeting(tree: &str, initialization: Value) -> Value {
    json!({
        // Not this process's number: a sandbox has numbers of its own, and a
        // server that finds nobody there takes itself to be left alone.
        "processId": null,
        "clientInfo": { "name": "Proofread" },
        "rootUri": tree,
        "workspaceFolders": folders(tree),
        "initializationOptions": initialization,
        "capabilities": {
            "general": { "positionEncodings": ["utf-8", "utf-16"] },
            "window": { "workDoneProgress": true },
            "workspace": {
                "configuration": true,
                "workspaceFolders": true,
                "didChangeWatchedFiles": { "dynamicRegistration": true },
            },
            "textDocument": {
                "synchronization": {},
                "definition": { "linkSupport": true },
                "references": {},
                "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
            },
            "experimental": { "serverStatusNotification": true },
        },
    })
}

fn folders(tree: &str) -> Value {
    json!([{ "uri": tree, "name": "code" }])
}

/// What was set for the section itself, or inside the nearest section around it.
fn setting(settings: &BTreeMap<String, Value>, section: &str) -> Value {
    let mut around = section;
    let mut inside = Vec::new();
    loop {
        if let Some(found) = settings.get(around) {
            return inside
                .iter()
                .rev()
                .try_fold(found, |value, name: &&str| value.get(name))
                .cloned()
                .unwrap_or_default();
        }
        if around.is_empty() {
            return Value::Null;
        }
        let (outer, name) = around.rsplit_once('.').unwrap_or(("", around));
        inside.push(name);
        around = outer;
    }
}

/// One line of what a server says, without what a terminal would obey.
fn clean(said: &str) -> String {
    let mut text = String::new();
    let mut characters = said.trim().chars().peekable();
    while let Some(character) = characters.next() {
        if text.len() >= MAX_ERROR_LINE {
            text.push('…');
            break;
        }
        if character == '\u{1b}' && characters.next_if_eq(&'[').is_some() {
            characters.by_ref().find(char::is_ascii_alphabetic);
        } else if character.is_whitespace() {
            if !text.ends_with(' ') {
                text.push(' ');
            }
        } else if !character.is_control() {
            text.push(character);
        }
    }
    text
}

fn spoken(time: Duration) -> String {
    let seconds = time.as_secs_f32().ceil();
    if seconds >= 120.0 {
        format!("{} minutes", (seconds / 60.0).round())
    } else {
        format!("{seconds} seconds")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &[u8]) -> Result<Option<Value>, String> {
        read_message(&mut &text[..])
    }

    #[test]
    fn a_message_is_read_after_its_headers() {
        let text = b"Content-Type: x\r\ncontent-length: 2\r\n\r\n[]rest";
        assert_eq!(read(text), Ok(Some(json!([]))));
        assert_eq!(read(b""), Ok(None));
    }

    #[test]
    fn what_is_no_message_is_refused_without_reading_on_for_ever() {
        let endless = vec![b'x'; 100_000];
        let many = b"A: b\r\n".repeat(100);
        for text in [
            &b"Hello\n"[..],
            b"\r\n[]",
            b"Content-Length: many\r\n\r\n",
            b"Content-Length: -1\r\n\r\n",
            b"Content-Length: 99999999999\r\n\r\n",
            b"Content-Length: 9\r\n\r\n[]",
            b"Content-Length: 2\r\n\r\n{]",
            b"Content-Length: 2",
            &endless,
            &many,
        ] {
            assert!(read(text).is_err());
        }
    }

    #[test]
    fn a_setting_is_found_by_its_section_or_inside_one_around_it() {
        let settings = BTreeMap::from([
            (String::new(), json!({ "gopls": { "a": 1 }, "other": 2 })),
            ("rust-analyzer".to_owned(), json!({ "cargo": { "x": 3 } })),
        ]);
        assert_eq!(setting(&settings, "rust-analyzer.cargo.x"), json!(3));
        assert_eq!(setting(&settings, "rust-analyzer.none.x"), Value::Null);
        assert_eq!(setting(&settings, "gopls"), json!({ "a": 1 }));
        assert_eq!(setting(&settings, "")["other"], json!(2));
        assert_eq!(setting(&BTreeMap::new(), "a.b"), Value::Null);
    }

    #[test]
    fn what_a_server_says_is_one_short_line_of_text() {
        assert_eq!(
            clean("\u{1b}[31merror\u{1b}[0m:\n\t bad\u{7}\n"),
            "error: bad"
        );
        assert!(clean(&"é".repeat(1000)).len() < 310);
    }
}
