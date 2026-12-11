//! A connection's life: a helper that will not start, says why, answers out of
//! order, dies mid-answer or hangs, through fake connectors.

use std::io::{BufRead as _, Write as _};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proofread_remote_client::{Alias, Channel, Connection, Connector, Deadlines, RemoteHosts};
use proofread_remote_protocol::{
    Answer, AnswerFrame, Hello, MAX_FRAME_BYTES, Request, RequestFrame, read_frame, write_frame,
};

fn alias(name: &str) -> Alias {
    Alias::new(name).expect("an alias")
}

fn problem(error: std::io::Error) -> proofread_git::Problem {
    proofread_git::Problem::new(error.to_string())
}

/// Deadlines long enough that nothing below finishes because of them.
fn patient() -> Deadlines {
    Deadlines::new(Duration::from_secs(60), Duration::from_secs(60))
}

/// A connector that runs `script` under `sh`, as ssh runs the helper.
fn script(script: impl Into<String>) -> Arc<dyn Connector> {
    let script = script.into();
    Arc::new(move |_: &Alias| {
        let mut command = Command::new("sh");
        command.args(["-c", &script]);
        Channel::spawn(command)
    })
}

/// The hello this build sends, as a line a script can print.
fn hello_line() -> String {
    serde_json::to_string(&Hello::current()).expect("a hello")
}

/// A helper on a thread: it greets with `hello`, reads the app's, then hands
/// the request lines and its output to `serve`.
fn on_thread(
    hello: Hello,
    serve: impl Fn(&mut dyn Iterator<Item = RequestFrame>, &mut std::io::PipeWriter)
    + Send
    + Sync
    + 'static,
) -> Arc<dyn Connector> {
    let serve = Arc::new(serve);
    Arc::new(move |_: &Alias| {
        let (helper_input, app_output) = std::io::pipe().map_err(problem)?;
        let (app_input, mut helper_output) = std::io::pipe().map_err(problem)?;
        let hello = hello.clone();
        let serve = Arc::clone(&serve);
        std::thread::spawn(move || {
            let mut input = std::io::BufReader::new(helper_input);
            if write_frame(&mut helper_output, &hello).is_err() {
                return;
            }
            if !matches!(read_frame::<Hello>(&mut input), Ok(Some(_))) {
                return;
            }
            let mut requests = std::iter::from_fn(|| read_frame(&mut input).ok().flatten());
            serve(&mut requests, &mut helper_output);
        });
        Ok(Channel::new(app_input, app_output))
    })
}

fn remotes(id: u64) -> Request {
    Request::ReadRemotes {
        path: format!("/srv/{id}").into(),
    }
}

/// The path a `ReadRemotes` request names, answered back as a refusal so a
/// caller can tell whose answer it got.
fn echo(request: &Request) -> Answer {
    match request {
        Request::ReadRemotes { path } => Answer::Refused(path.display().to_string()),
        _ => Answer::Refused("another request".to_owned()),
    }
}

fn refused(answer: Result<Answer, proofread_git::Problem>) -> String {
    match answer {
        Ok(Answer::Refused(text)) => text,
        other => panic!("a refusal: {other:?}"),
    }
}

#[test]
fn a_helper_that_exits_at_once_says_the_host_cannot_be_reached() {
    let started = Instant::now();
    let failed = Connection::open_within(script("exit 255").as_ref(), &alias("test"), patient())
        .err()
        .expect("no connection");
    assert!(failed.message().starts_with("Can't reach test"), "{failed}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "and says so at once"
    );
}

#[test]
fn ssh_refusing_the_key_asks_for_a_terminal_connection_first() {
    let connector = script("echo 'ada@test: Permission denied (publickey).' >&2; exit 255");
    let failed = Connection::open_within(connector.as_ref(), &alias("test"), patient())
        .err()
        .expect("no connection");
    assert_eq!(
        failed.message(),
        "test needs a password or confirmation: connect once with `ssh test` in a terminal, \
         then Retry."
    );
}

#[test]
fn a_host_without_the_helper_says_it_is_missing() {
    let connector = script("echo 'fish: Unknown command: proofread-remote' >&2; exit 127");
    let failed = Connection::open_within(connector.as_ref(), &alias("test"), patient())
        .err()
        .expect("no connection");
    assert!(
        failed
            .message()
            .starts_with("Proofread's helper is missing on test."),
        "{failed}"
    );
}

#[test]
fn a_helper_of_another_version_is_refused_by_name() {
    let old = Hello {
        protocol: 0,
        build: "0.0.0-old".to_owned(),
    };
    let connector = on_thread(old, |_, _| {});
    let failed = Connection::open_within(connector.as_ref(), &alias("test"), patient())
        .err()
        .expect("no connection");
    assert!(
        failed
            .message()
            .starts_with("The helper on test is another version."),
        "{failed}"
    );
    assert!(failed.message().contains("0.0.0-old"), "{failed}");
}

#[test]
fn a_helper_that_never_greets_is_given_up_on_at_the_connect_deadline() {
    let silent: Arc<dyn Connector> = script("sleep 30");
    let deadlines = Deadlines::new(Duration::from_millis(200), Duration::from_secs(60));
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        done.send(Connection::open_within(silent.as_ref(), &alias("test"), deadlines).err())
            .ok();
    });
    let failed = finished
        .recv_timeout(Duration::from_secs(5))
        .expect("the connect gives up")
        .expect("no connection");
    assert!(failed.message().starts_with("Can't reach test"), "{failed}");
}

#[test]
fn a_call_the_helper_never_answers_ends_at_the_call_deadline() {
    let mute = on_thread(Hello::current(), |requests, _| for _ in requests {});
    let deadlines = Deadlines::new(Duration::from_secs(60), Duration::from_millis(200));
    let connection =
        Connection::open_within(mute.as_ref(), &alias("test"), deadlines).expect("connected");
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        done.send(connection.call(remotes(1)).err()).ok();
    });
    let failed = finished
        .recv_timeout(Duration::from_secs(5))
        .expect("the call gives up")
        .expect("no answer");
    assert!(failed.message().contains("test"), "{failed}");
}

#[test]
fn every_call_in_flight_returns_within_a_second_when_the_helper_dies_mid_answer() {
    // The helper reads the app's hello and three requests, starts an answer
    // and dies.
    let connector = script(format!(
        "printf '%s\\n' '{}'; read a; read b; read c; read d; printf '{{\"id\":1,\"ans'; exit 1",
        hello_line()
    ));
    let connection = Arc::new(
        Connection::open_within(connector.as_ref(), &alias("test"), patient()).expect("connected"),
    );
    let started = Instant::now();
    let callers: Vec<_> = (1..=3)
        .map(|id| {
            let connection = Arc::clone(&connection);
            std::thread::spawn(move || connection.call(remotes(id)))
        })
        .collect();
    for caller in callers {
        let answer = caller.join().expect("the caller returns");
        assert!(answer.is_err(), "{answer:?}");
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "within a second: {:?}",
        started.elapsed()
    );
}

/// The process id a script wrote to `file`.
fn written_pid(file: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(text) = std::fs::read_to_string(file)
            && text.ends_with('\n')
        {
            return text.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "the helper wrote its pid");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_helper_that_dies_is_reaped_while_the_connection_is_kept() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let pid_file = dir.path().join("pid");
    let connector = script(format!(
        "echo $$ > '{}'; printf '%s\\n' '{}'; read a; read b; exit 1",
        pid_file.display(),
        hello_line()
    ));
    let hosts = RemoteHosts::new(connector).with_deadlines(patient());
    let answer = hosts.read_remotes(&alias("test"), Path::new("/srv/repo"));
    assert!(answer.is_err(), "the helper died: {answer:?}");
    let process = Path::new("/proc").join(written_pid(&pid_file));
    let deadline = Instant::now() + Duration::from_secs(1);
    while process.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !process.exists(),
        "no zombie is left behind: {}",
        std::fs::read_to_string(process.join("stat")).unwrap_or_default()
    );
}

#[test]
fn a_failing_host_reports_its_problem_instead_of_no_remotes() {
    let hosts = RemoteHosts::new(script("exit 255")).with_deadlines(patient());
    let failed = hosts
        .read_remotes(&alias("test"), Path::new("/srv/repo"))
        .expect_err("the host's problem");
    assert!(failed.message().starts_with("Can't reach test"), "{failed}");
}

#[test]
fn answers_in_another_order_reach_the_caller_that_asked() {
    // The helper waits for both requests, then answers the second first.
    let connector = on_thread(Hello::current(), |requests, output| {
        let first = requests.next().expect("a first request");
        let second = requests.next().expect("a second request");
        for RequestFrame { id, request } in [second, first] {
            let answer = echo(&request);
            write_frame(output, &AnswerFrame { id, answer }).expect("answer");
        }
        for _ in requests {}
    });
    let connection = Arc::new(
        Connection::open_within(connector.as_ref(), &alias("test"), patient()).expect("connected"),
    );
    let callers: Vec<_> = (1..=2)
        .map(|id| {
            let connection = Arc::clone(&connection);
            std::thread::spawn(move || refused(connection.call(remotes(id))))
        })
        .collect();
    let answers: Vec<String> = callers
        .into_iter()
        .map(|caller| caller.join().expect("the caller returns"))
        .collect();
    assert_eq!(answers, ["/srv/1", "/srv/2"]);
}

#[test]
fn concurrent_callers_share_one_connection_and_each_gets_its_own_answer() {
    let connector = on_thread(Hello::current(), |requests, output| {
        // Answer each as it comes, from the back of a small batch.
        let mut batch = Vec::new();
        for frame in requests {
            batch.push(frame);
            if batch.len() == 4 {
                for RequestFrame { id, request } in batch.drain(..).rev() {
                    let answer = echo(&request);
                    write_frame(output, &AnswerFrame { id, answer }).expect("answer");
                }
            }
        }
    });
    let hosts = Arc::new(RemoteHosts::new(connector).with_deadlines(patient()));
    let callers: Vec<_> = (1..=8)
        .map(|id| {
            let hosts = Arc::clone(&hosts);
            std::thread::spawn(move || {
                let path = format!("/srv/{id}");
                let answer = hosts.read_remotes(&alias("test"), Path::new(&path));
                (path, answer.expect_err("a refusal").message().to_owned())
            })
        })
        .collect();
    for caller in callers {
        let (asked, answered) = caller.join().expect("the caller returns");
        assert_eq!(asked, answered);
    }
}

#[test]
fn an_answer_over_the_frame_cap_ends_the_connection_without_hanging() {
    let connector = on_thread(Hello::current(), |requests, output| {
        if requests.next().is_some() {
            let long = vec![b'x'; MAX_FRAME_BYTES + 1];
            output.write_all(&long).ok();
            output.flush().ok();
        }
        for _ in requests {}
    });
    let connection =
        Connection::open_within(connector.as_ref(), &alias("test"), patient()).expect("connected");
    let failed = connection.call(remotes(1)).expect_err("no answer");
    assert!(failed.message().contains("larger than"), "{failed}");
    assert!(connection.is_closed(), "nothing more can be read from it");
}

#[test]
fn a_malformed_answer_fails_only_its_own_call() {
    let connector = on_thread(Hello::current(), |requests, output| {
        for RequestFrame { id, request } in requests {
            if id == 1 {
                writeln!(output, "{{\"id\":1,\"answer\":\"not an answer\"}}").expect("answer");
                output.flush().ok();
            } else {
                let answer = echo(&request);
                write_frame(output, &AnswerFrame { id, answer }).expect("answer");
            }
        }
    });
    let connection =
        Connection::open_within(connector.as_ref(), &alias("test"), patient()).expect("connected");
    let failed = connection.call(remotes(1)).expect_err("a malformed answer");
    assert!(failed.message().contains("could not be read"), "{failed}");
    assert_eq!(refused(connection.call(remotes(2))), "/srv/2");
}

#[test]
fn a_host_that_hangs_while_connecting_does_not_hold_up_another() {
    let (entered, slow_entered) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let entered = Mutex::new(entered);
    let released = Mutex::new(released);
    let answering = on_thread(Hello::current(), |requests, output| {
        for RequestFrame { id, request } in requests {
            let answer = echo(&request);
            write_frame(output, &AnswerFrame { id, answer }).expect("answer");
        }
    });
    let connector: Arc<dyn Connector> = Arc::new(move |alias: &Alias| {
        if alias.as_str() == "slow" {
            entered.lock().expect("entered").send(()).ok();
            released.lock().expect("released").recv().ok();
            return Err(proofread_git::Problem::new("gave up"));
        }
        answering.connect(alias)
    });
    let hosts = Arc::new(RemoteHosts::new(connector).with_deadlines(patient()));
    let slow = {
        let hosts = Arc::clone(&hosts);
        std::thread::spawn(move || hosts.read_remotes(&alias("slow"), Path::new("/srv/slow")))
    };
    slow_entered
        .recv_timeout(Duration::from_secs(5))
        .expect("the slow host is connecting");
    let (done, finished) = mpsc::channel();
    {
        let hosts = Arc::clone(&hosts);
        std::thread::spawn(move || {
            done.send(hosts.read_remotes(&alias("fast"), Path::new("/srv/fast")))
                .ok();
        });
    }
    let answer = finished.recv_timeout(Duration::from_secs(2));
    release.send(()).ok();
    slow.join().expect("the slow read returns").ok();
    let answer = answer.expect("the other host answers while the first hangs");
    assert_eq!(
        answer.expect_err("a refusal").message(),
        "/srv/fast",
        "its own answer"
    );
}

/// The connection to a host drops between reads: the next read starts a new
/// one by itself.
#[test]
fn a_read_after_the_connection_dropped_starts_a_new_one() {
    let connects = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&connects);
    // The first helper answers one request and exits; the next ones answer all.
    let connector: Arc<dyn Connector> = Arc::new(move |_: &Alias| {
        let mut count = counted.lock().expect("count");
        *count += 1;
        let once = *count == 1;
        let (helper_input, app_output) = std::io::pipe().map_err(problem)?;
        let (app_input, mut helper_output) = std::io::pipe().map_err(problem)?;
        std::thread::spawn(move || {
            let mut input = std::io::BufReader::new(helper_input);
            write_frame(&mut helper_output, &Hello::current()).ok();
            read_frame::<Hello>(&mut input).ok();
            let mut line = String::new();
            while input.read_line(&mut line).is_ok_and(|read| read > 0) {
                let RequestFrame { id, request } = serde_json::from_str(&line).expect("a request");
                let answer = echo(&request);
                write_frame(&mut helper_output, &AnswerFrame { id, answer }).ok();
                line.clear();
                if once {
                    return;
                }
            }
        });
        Ok(Channel::new(app_input, app_output))
    });
    let hosts = RemoteHosts::new(connector).with_deadlines(patient());
    let test = alias("test");
    for path in ["/srv/first", "/srv/second"] {
        let answer = hosts.read_remotes(&test, Path::new(path));
        assert_eq!(answer.expect_err("a refusal").message(), path);
    }
    assert_eq!(*connects.lock().expect("count"), 2, "one new connection");
}
