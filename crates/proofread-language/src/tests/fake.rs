//! A language server that does as it is told. It is this test program itself,
//! started again: what the test harness prints goes nowhere, and the server
//! speaks on another number, which is the pipe it was started with.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::servers::{Launch, Readiness};

const TOLD: &str = "PROOFREAD_FAKE_SERVER";
const TREE: &str = "$TREE";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Says {
    #[default]
    Status,
    TroubledStatus,
    Progress,
    Nothing,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Fake {
    /// Where its log is, and the files it waits for.
    pub(super) folder: PathBuf,
    /// By method. `$TREE` in a string is the address of the tree.
    pub(super) answers: BTreeMap<String, Value>,
    /// By method and a part of what is asked, before those of the method alone.
    pub(super) cases: Vec<(String, Value, Value)>,
    pub(super) says: Says,
    /// It says so for as long as it runs.
    pub(super) load_failure: Option<String>,
    /// It says that it is ready, and has anything to answer, once there is this
    /// file.
    pub(super) ready_with: Option<String>,
    pub(super) counts_bytes: bool,
    pub(super) asks: Vec<(String, Value)>,
    /// How often it says that something has changed before it answers.
    pub(super) modified: usize,
    /// It answers this method only after the other.
    pub(super) after: Option<(String, String)>,
    pub(super) crashes_on: Option<String>,
    pub(super) crashes_once: bool,
    pub(super) is_silent_on: Option<String>,
    pub(super) writes_nonsense: bool,
    pub(super) writes_much: bool,
    pub(super) sleep: Option<PathBuf>,
}

impl Fake {
    pub(super) fn launch(&self) -> Launch {
        let program = std::env::current_exe().unwrap();
        let script = "exec 3>&1 >/dev/null; exec \"$0\" \"$@\"";
        let mut arguments = vec!["-c".into(), script.into(), program.clone().into()];
        arguments.extend(
            [
                "tests::fake::serves_when_it_is_told_to",
                // Never the name of a test: it tells the processes apart.
                self.folder.to_str().unwrap(),
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ]
            .map(Into::into),
        );
        Launch {
            program: "/bin/sh".into(),
            arguments,
            environment: [(TOLD.into(), serde_json::to_string(self).unwrap().into())].into(),
            initialization: json!({ "option": 1 }),
            settings: [("fake".to_owned(), json!({ "deep": { "x": 7 } }))].into(),
            readiness: match self.says {
                Says::Status | Says::TroubledStatus => Readiness::ServerStatus,
                Says::Progress => Readiness::Progress,
                Says::Nothing => Readiness::Answers,
            },
            readable: vec![program.parent().unwrap().to_owned()],
            writable: vec![self.folder.clone()],
            outside: Vec::new(),
            open: Vec::new(),
            shared: Vec::new(),
            notes: Vec::new(),
        }
    }

    pub(super) fn log(&self) -> Vec<Value> {
        fs::read_to_string(self.folder.join("log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// What was sent to it with this method, by every server so far.
    pub(super) fn heard(&self, method: &str) -> Vec<Value> {
        self.log()
            .into_iter()
            .filter(|line| line["heard"]["method"] == method)
            .map(|line| line["heard"]["params"].clone())
            .collect()
    }

    pub(super) fn processes(&self) -> Vec<i32> {
        self.log()
            .iter()
            .filter_map(|line| line["process"].as_i64())
            .map(|number| number.try_into().unwrap())
            .collect()
    }
}

impl Fake {
    fn is_ready(&self) -> bool {
        let gate = self.ready_with.as_ref();
        gate.is_none_or(|gate| self.folder.join(gate).exists())
    }
}

struct Server {
    told: Fake,
    tree: String,
    input: BufReader<File>,
    output: Arc<Mutex<File>>,
    held: Option<Value>,
}

#[test]
fn serves_when_it_is_told_to() {
    let Some(told) = std::env::var(TOLD).ok() else {
        return;
    };
    let server = Server {
        told: serde_json::from_str(&told).unwrap(),
        tree: String::new(),
        input: BufReader::new(File::open("/dev/fd/0").unwrap()),
        output: Arc::new(Mutex::new(
            OpenOptions::new().write(true).open("/dev/fd/3").unwrap(),
        )),
        held: None,
    };
    server.run();
    std::process::exit(0);
}

impl Server {
    fn run(mut self) {
        self.note(&json!({ "process": std::process::id() }));
        if let Some(sleep) = &self.told.sleep {
            #[allow(clippy::zombie_processes, reason = "it is to be left behind")]
            let child = std::process::Command::new(sleep)
                .arg("1000")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            self.note(&json!({ "process": child.id() }));
        }
        if self.told.writes_nonsense {
            let nonsense = b"Hello, I am a server.\n";
            self.output.lock().unwrap().write_all(nonsense).unwrap();
        }
        if self.told.writes_much {
            eprintln!("{}", "much\n".repeat(200_000));
            for _ in 0..200 {
                self.send(&json!({ "method": "window/logMessage",
                    "params": { "message": "x".repeat(10_000) } }));
            }
        }
        while let Some(message) = self.read() {
            self.note(&json!({ "heard": message }));
            self.hear(&message);
        }
    }

    fn note(&self, line: &Value) {
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.told.folder.join("log"))
            .unwrap();
        log.write_all(format!("{line}\n").as_bytes()).unwrap();
    }

    fn read(&mut self) -> Option<Value> {
        let mut length = 0;
        loop {
            let mut line = String::new();
            if self.input.read_line(&mut line).unwrap() == 0 {
                return None;
            }
            if let Some(value) = line.strip_prefix("Content-Length: ") {
                length = value.trim().parse().unwrap();
            }
            if line == "\r\n" {
                let mut content = vec![0; length];
                self.input.read_exact(&mut content).unwrap();
                return serde_json::from_slice(&content).unwrap();
            }
        }
    }

    fn send(&self, message: &Value) {
        send(&self.output, message);
    }

    fn reply(&self, to: &Value, result: &Value) {
        self.send(&json!({ "jsonrpc": "2.0", "id": to["id"], "result": result }));
    }

    /// It answers on meanwhile, though it has read nothing yet.
    fn get_ready(&self) {
        let says = self.told.says;
        let (begins, ends) = match says {
            Says::Status | Says::TroubledStatus => {
                let is_well = says == Says::Status;
                (vec![status(false, is_well)], status(true, is_well))
            }
            Says::Progress => (
                vec![
                    work(&json!({ "kind": "begin", "title": "Reading" })),
                    work(&json!({ "kind": "report", "percentage": 40 })),
                ],
                work(&json!({ "kind": "end" })),
            ),
            Says::Nothing => return,
        };
        for message in &begins {
            self.send(message);
        }
        if let Some(why) = &self.told.load_failure {
            let failed = json!({
                "kind": "begin", "title": "Error loading workspace", "message": why
            });
            self.send(&json!({ "method": "$/progress",
                "params": { "token": "failure", "value": failed } }));
        }
        let (told, output) = (self.told.clone(), Arc::clone(&self.output));
        std::thread::spawn(move || {
            while !told.is_ready() {
                std::thread::sleep(Duration::from_millis(5));
            }
            send(&output, &ends);
        });
    }

    fn hear(&mut self, message: &Value) {
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        if self.told.crashes_on.as_deref() == Some(&method) {
            let mark = self.told.folder.join("crashed");
            if !(self.told.crashes_once && mark.exists()) {
                fs::write(mark, "").unwrap();
                eprintln!("\u{1b}[31mit broke\u{1b}[0m");
                std::process::exit(3);
            }
        }
        if self.told.is_silent_on.as_deref() == Some(&method) {
            return;
        }
        match method.as_str() {
            "initialize" => {
                self.tree = message["params"]["rootUri"].as_str().unwrap().to_owned();
                let encoding = if self.told.counts_bytes {
                    json!("utf-8")
                } else {
                    Value::Null
                };
                self.reply(
                    message,
                    &json!({ "capabilities": { "positionEncoding": encoding } }),
                );
            }
            "initialized" => {
                for (at, (method, params)) in self.told.asks.clone().into_iter().enumerate() {
                    self.send(
                        &json!({ "id": format!("own-{at}"), "method": method, "params": params }),
                    );
                }
                self.get_ready();
            }
            "shutdown" => self.reply(message, &Value::Null),
            "exit" => std::process::exit(0),
            _ if message["id"].is_u64() && !method.is_empty() => self.answer(message, &method),
            _ => {}
        }
    }

    fn answer(&mut self, message: &Value, method: &str) {
        if self.told.modified > 0 {
            self.told.modified -= 1;
            let code = if self.told.modified.is_multiple_of(2) {
                -32801
            } else {
                -32802
            };
            self.send(&json!({ "id": message["id"], "error": { "code": code, "message": "" } }));
            return;
        }
        if let Some((held, until)) = self.told.after.clone() {
            if method == held {
                self.held = Some(message.clone());
                return;
            }
            self.give(message, method);
            if method == until
                && let Some(message) = self.held.take()
            {
                self.give(&message, &held);
            }
            return;
        }
        self.give(message, method);
    }

    fn give(&self, message: &Value, method: &str) {
        // As the real ones do: nothing, and no word that it is too early.
        let answer = if self.told.is_ready() {
            let case = self.told.cases.iter().find(|(of, part, _)| {
                of == method && holds(&message["params"], &placed(part, &self.tree))
            });
            let answer = case.map(|(_, _, answer)| answer);
            let answer = answer.or_else(|| self.told.answers.get(method));
            answer.cloned().unwrap_or_default()
        } else {
            json!([])
        };
        if let Some(error) = answer.get("error") {
            self.send(&json!({ "id": message["id"], "error": error }));
            return;
        }
        let answer = placed(&answer, &self.tree);
        self.reply(message, &answer);
    }
}

fn holds(all: &Value, part: &Value) -> bool {
    match part {
        Value::Object(part) => part.iter().all(|(name, part)| holds(&all[name], part)),
        part => all == part,
    }
}

fn send(output: &Mutex<File>, message: &Value) {
    let text = message.to_string();
    let framed = format!("Content-Length: {}\r\n\r\n{text}", text.len());
    output.lock().unwrap().write_all(framed.as_bytes()).unwrap();
}

fn work(value: &Value) -> Value {
    json!({ "method": "$/progress", "params": { "token": 1, "value": value } })
}

fn status(is_quiescent: bool, is_well: bool) -> Value {
    json!({ "method": "experimental/serverStatus", "params": {
        "quiescent": is_quiescent,
        "health": if is_well { "ok" } else { "error" },
        "message": "no project was found",
    } })
}

fn placed(value: &Value, tree: &str) -> Value {
    serde_json::from_str(&value.to_string().replace(TREE, tree)).unwrap()
}

/// The address and the span of a name.
pub(super) fn location(path: &str, line: usize, from: usize, to: usize) -> Value {
    let uri = if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("{TREE}/{path}")
    };
    json!({ "uri": uri, "range": span(line, from, line, to) })
}

pub(super) fn span(line: usize, from: usize, end: usize, to: usize) -> Value {
    json!({
        "start": { "line": line, "character": from },
        "end": { "line": end, "character": to },
    })
}

/// The program, looked for as a shell would.
pub(super) fn found(program: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|folder| folder.join(program))
        .find(|file| file.is_file())
        .unwrap_or_else(|| Path::new("/bin").join(program))
}
