//! The helper as it runs on a host, with language servers of its own.

use std::io::BufReader;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use proofread_language::{
    Ask, Failure, Isolation, Language, Place, Progress, Question, Source, Stage, Tree,
};
use proofread_remote_protocol::{
    Answer, AnswerFrame, Hello, Request, RequestFrame, read_frame, write_frame,
};

fn commit(path: &Path) -> String {
    let repository = git2::Repository::init_bare(path).expect("a new repository");
    let blob = repository.blob(b"package main\n").expect("a blob");
    let mut tree = repository.treebuilder(None).expect("a tree builder");
    tree.insert("main.go", blob, git2::FileMode::Blob.into())
        .expect("add the file");
    tree.write().expect("a tree").to_string()
}

#[test]
fn a_question_is_worked_on_between_requests_and_leaves_no_copy() {
    let home = tempfile::tempdir().expect("a home");
    let path = home.path().join("app.git");
    let tree = commit(&path);
    let mut helper = Command::new(env!("CARGO_BIN_EXE_proofread-remote"))
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/nowhere")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the helper starts");
    let mut input = helper.stdin.take().expect("its input");
    let mut output = BufReader::new(helper.stdout.take().expect("its output"));
    let hello: Hello = read_frame(&mut output).expect("reads").expect("a hello");
    write_frame(&mut input, &hello).expect("a hello back");
    let mut id = 0;
    let mut call = |request: &Request| {
        id += 1;
        let request = request.clone();
        write_frame(&mut input, &RequestFrame { id, request }).expect("send");
        let answer: AnswerFrame = read_frame(&mut output).expect("reads").expect("an answer");
        assert_eq!(answer.id, id);
        answer.answer
    };

    let question = Request::AskLanguage {
        path,
        ask: Ask {
            tree: Tree {
                repository: "ssh://dev/app.git".to_owned(),
                id: tree,
            },
            question: Question::Definition(Place {
                path: "main.go".to_owned(),
                line: 1,
                column: 8,
            }),
            checkout: None,
            programs: [(Language::Go, "/nowhere/gopls".into())].into(),
            isolation: Isolation::Preferred,
            first: Vec::new(),
        },
    };
    let writing = Progress::Working(Stage::WritingFiles);
    assert_eq!(call(&question), Answer::Language(Ok(writing)));
    let started = Instant::now();
    let done = loop {
        match call(&question) {
            Answer::Language(Ok(Progress::Working(_))) => {
                assert!(started.elapsed() < Duration::from_secs(60), "no answer");
                std::thread::sleep(Duration::from_millis(5));
            }
            done => break done,
        }
    };
    assert!(
        matches!(
            &done,
            Answer::Language(Ok(Progress::Failed(Failure::NoServer {
                language: Language::Go,
                ..
            })))
        ),
        "{done:?}"
    );
    let secret = Source::Outside {
        label: "secret".to_owned(),
        path: "/etc/passwd".into(),
    };
    let read = call(&Request::ReadOutside { source: secret });
    assert!(matches!(read, Answer::SourceText(Err(_))), "{read:?}");

    drop(input);
    assert!(helper.wait().expect("the helper ends").success());
    let copies = home.path().join(".cache/proofread/trees/0");
    let left = std::fs::read_dir(copies).expect("the folder of the copies");
    assert_eq!(left.count(), 0);
}
