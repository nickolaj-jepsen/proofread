use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proofread_git::Problem;
use proofread_language::{
    Answer as Named, Ask, Failure, Found, Isolation, Languages, MAX_SOURCE_BYTES, Place, Progress,
    Question, Source, Stage, Tree,
};
use proofread_remote_client::{Alias, Channel, Connector, Deadlines, RemoteHosts};

fn problem(error: std::io::Error) -> Problem {
    Problem::new(error.to_string())
}

/// Hosts that these answer for, and what ends each connection there has been.
fn hosts(languages: Languages) -> (RemoteHosts, Arc<Mutex<Vec<std::io::PipeWriter>>>) {
    let inputs: Arc<Mutex<Vec<std::io::PipeWriter>>> = Arc::default();
    let kept = Arc::clone(&inputs);
    let connector: Arc<dyn Connector> = Arc::new(move |_: &Alias| {
        let (helper_input, app_output) = std::io::pipe().map_err(problem)?;
        let (app_input, helper_output) = std::io::pipe().map_err(problem)?;
        let cut = app_output.try_clone().map_err(problem)?;
        kept.lock().expect("the inputs").push(cut);
        let languages = languages.clone();
        std::thread::spawn(move || {
            proofread_remote::serve_with_languages(helper_input, helper_output, languages)
        });
        Ok(Channel::new(app_input, app_output))
    });
    (RemoteHosts::new(connector), inputs)
}

fn alias() -> Alias {
    Alias::new("dev").expect("an alias")
}

fn uses_of(line: usize) -> Ask {
    Ask {
        tree: Tree {
            repository: "ssh://dev/srv/app/.git".to_owned(),
            id: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        },
        question: Question::Uses(Place {
            path: "src/a.rs".to_owned(),
            line,
            column: 3,
        }),
        checkout: Some("/srv/app".into()),
        programs: [].into(),
        isolation: Isolation::Required,
        first: vec!["src/b.rs".to_owned()],
    }
}

fn found() -> Found {
    Found {
        source: Source::Outside {
            label: "std/src/path.rs".to_owned(),
            path: "/lib/std/src/path.rs".into(),
        },
        line: 7,
        name: 3..6,
        text: "fn new() {}".to_owned(),
        is_test: false,
    }
}

fn done(uses: Vec<Found>) -> Progress {
    Progress::Done {
        answer: Named::Uses { uses, left_out: 0 },
        notes: Vec::new(),
    }
}

fn nothing_outside(_: &Source) -> Result<String, String> {
    Err("It is not known.".to_owned())
}

#[test]
fn a_host_is_asked_until_it_has_an_answer_and_reads_the_file_it_names() {
    let asked = AtomicUsize::new(0);
    let languages = Languages::answered_by(
        move |ask| {
            assert_eq!(*ask, uses_of(3));
            match asked.fetch_add(1, Ordering::Relaxed) {
                0 => Progress::Working(Stage::WritingFiles),
                1 => Progress::Working(Stage::Indexing(Some(40))),
                _ => done(vec![found()]),
            }
        },
        |source| {
            assert_eq!(*source, found().source);
            Ok("fn new() {}\n".to_owned())
        },
    );
    let (hosts, _) = hosts(languages);
    let ask = || hosts.ask_language(&alias(), Path::new("/srv/app"), &uses_of(3));
    assert_eq!(ask(), Ok(Progress::Working(Stage::WritingFiles)));
    assert_eq!(ask(), Ok(Progress::Working(Stage::Indexing(Some(40)))));
    assert_eq!(ask(), Ok(done(vec![found()])));
    let text = hosts.read_outside(&alias(), &found().source);
    assert_eq!(text, Ok("fn new() {}\n".to_owned()));
}

#[test]
fn a_question_lost_with_its_connection_is_a_problem_once() {
    let languages = Languages::answered_by(|_| Progress::Working(Stage::Asking), nothing_outside);
    let (hosts, inputs) = hosts(languages);
    let ask = |line| hosts.ask_language(&alias(), Path::new("/srv/app"), &uses_of(line));
    assert_eq!(ask(1), Ok(Progress::Working(Stage::Asking)));
    let cut = |inputs: &Mutex<Vec<std::io::PipeWriter>>| {
        use std::io::Write as _;
        let mut inputs = inputs.lock().expect("the inputs");
        let input = inputs.last_mut().expect("a connection");
        // The helper ends on a line that it cannot place.
        input.write_all(b"\n\n").expect("a cut connection");
    };
    cut(&inputs);
    let lost = ask(1).expect_err("the host forgot it");
    assert!(
        lost.message().contains("Lost the connection to dev"),
        "{lost}"
    );
    assert_eq!(ask(1), Ok(Progress::Working(Stage::Asking)));
    cut(&inputs);
    // One that the host had not begun with starts on a new connection.
    assert_eq!(ask(2), Ok(Progress::Working(Stage::Asking)));
}

#[test]
fn an_answer_that_could_not_be_shown_is_a_problem() {
    let languages = Languages::answered_by(
        |ask| {
            let mut found = found();
            match ask.question.place().line {
                1 => found.name = 3..400,
                2 => found.source = Source::Tree("../a.rs".to_owned()),
                _ => return Progress::Failed(Failure::Other("x".repeat(1024 * 1024))),
            }
            done(vec![found])
        },
        |_| Ok("x".repeat(MAX_SOURCE_BYTES + 1)),
    );
    let (hosts, _) = hosts(languages);
    for line in 1..=3 {
        let answer = hosts.ask_language(&alias(), Path::new("/srv/app"), &uses_of(line));
        assert!(answer.is_err(), "{line}: {answer:?}");
    }
    let text = hosts.read_outside(&alias(), &found().source);
    assert!(text.is_err());
}

// A path that is not UTF-8, which Windows cannot name.
#[cfg(unix)]
#[test]
fn what_cannot_be_asked_of_a_host_leaves_the_connection_as_it_is() {
    use std::os::unix::ffi::OsStringExt as _;
    let languages = Languages::answered_by(|_| done(Vec::new()), nothing_outside);
    let (hosts, inputs) = hosts(languages);
    let mut ask = uses_of(1);
    // Not text, so it could not be written as a message.
    let odd = std::ffi::OsString::from_vec(b"/srv/\xff".to_vec());
    ask.checkout = Some(odd.into());
    let refused = hosts.ask_language(&alias(), Path::new("/srv/app"), &ask);
    assert!(refused.is_err());
    assert!(inputs.lock().expect("the inputs").is_empty());
}

#[test]
fn stopping_the_servers_of_a_host_that_is_not_connected_does_not_connect() {
    let languages = Languages::answered_by(|_| done(Vec::new()), nothing_outside);
    let (hosts, inputs) = hosts(languages);
    hosts.stop_languages(&alias(), "ssh://dev/srv/app/.git");
    assert_eq!(inputs.lock().expect("the inputs").len(), 0);
    let ask = || hosts.ask_language(&alias(), Path::new("/srv/app"), &uses_of(1));
    assert_eq!(ask(), Ok(done(Vec::new())));
    hosts.stop_languages(&alias(), "ssh://dev/srv/app/.git");
    assert_eq!(ask(), Ok(done(Vec::new())));
    assert_eq!(inputs.lock().expect("the inputs").len(), 1);
}

#[test]
fn a_host_that_does_not_answer_is_given_up_on() {
    let languages = Languages::answered_by(
        |_| {
            std::thread::sleep(Duration::from_secs(2));
            done(Vec::new())
        },
        nothing_outside,
    );
    let (hosts, _) = hosts(languages);
    let hosts = hosts.with_deadlines(Deadlines::new(
        Duration::from_secs(60),
        Duration::from_millis(50),
    ));
    let answer = hosts.ask_language(&alias(), Path::new("/srv/app"), &uses_of(1));
    let given_up = answer.expect_err("no answer in time");
    assert!(given_up.message().contains("did not answer"), "{given_up}");
}
