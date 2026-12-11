//! A helper reached through a connector: on a thread, and over real ssh.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use proofread_git::RepositoryOpen;
use proofread_remote_client::{Alias, Channel, Connector, RemoteHosts, SshConnector};

/// A repository with `subjects` committed in order, oldest first.
fn repository(dir: &Path, subjects: &[&str]) -> PathBuf {
    let path = dir.join("repo");
    let repository = git2::Repository::init(&path).expect("a new repository");
    let author = git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1_700_000_000, 0))
        .expect("a signature");
    let tree = {
        let mut index = repository.index().expect("the index");
        let id = index.write_tree().expect("an empty tree");
        repository.find_tree(id).expect("the tree")
    };
    let mut parent = None;
    for subject in subjects {
        let parents: Vec<_> = parent.iter().collect();
        let id = repository
            .commit(Some("HEAD"), &author, &author, subject, &tree, &parents)
            .expect("commit");
        parent = Some(repository.find_commit(id).expect("the commit"));
    }
    path
}

/// `proofread_remote::serve` on a thread, through two pipes.
fn in_process() -> Arc<dyn Connector> {
    Arc::new(|_: &Alias| {
        let (helper_input, app_output) = std::io::pipe().map_err(problem)?;
        let (app_input, helper_output) = std::io::pipe().map_err(problem)?;
        std::thread::spawn(move || proofread_remote::serve(helper_input, helper_output));
        Ok(Channel::new(app_input, app_output))
    })
}

fn problem(error: std::io::Error) -> proofread_git::Problem {
    proofread_git::Problem::new(error.to_string())
}

fn subjects(hosts: &RemoteHosts, alias: &Alias, path: &Path) -> Vec<String> {
    let opened = hosts.open(alias, path);
    assert!(matches!(opened, RepositoryOpen::Ready(_)), "{opened:?}");
    let page = hosts
        .read_history_at(alias, path, None, None, 50)
        .expect("a history page");
    page.entries()
        .iter()
        .map(|entry| entry.subject().to_owned())
        .collect()
}

#[test]
fn a_helper_on_a_thread_opens_the_repository_and_reads_its_history() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let path = repository(dir.path(), &["First", "Second"]);
    let hosts = RemoteHosts::new(in_process());
    let alias = Alias::new("test").expect("an alias");
    assert_eq!(subjects(&hosts, &alias, &path), ["Second", "First"]);
    let missing = hosts.open(&alias, &dir.path().join("missing"));
    assert!(
        matches!(missing, RepositoryOpen::Unusable { .. }),
        "{missing:?}"
    );
}

/// A helper that answers every history read with a page claiming `usize::MAX`
/// commits in all.
fn boasting() -> Arc<dyn Connector> {
    use proofread_remote_protocol::{
        Answer, AnswerFrame, Hello, RequestFrame, read_frame, write_frame,
    };
    Arc::new(|_: &Alias| {
        let (helper_input, app_output) = std::io::pipe().map_err(problem)?;
        let (app_input, mut helper_output) = std::io::pipe().map_err(problem)?;
        std::thread::spawn(move || {
            let mut input = std::io::BufReader::new(helper_input);
            write_frame(&mut helper_output, &Hello::current()).expect("hello");
            read_frame::<Hello>(&mut input).expect("hello back");
            while let Ok(Some(RequestFrame { id, .. })) = read_frame(&mut input) {
                let page = serde_json::from_value(serde_json::json!({
                    "entries": [], "has_more": true, "total": usize::MAX, "ref_tips": []
                }))
                .expect("a page");
                let answer = Answer::History(Ok(page));
                if write_frame(&mut helper_output, &AnswerFrame { id, answer }).is_err() {
                    break;
                }
            }
        });
        Ok(Channel::new(app_input, app_output))
    })
}

#[test]
fn a_host_cannot_size_a_list_with_a_made_up_total() {
    let hosts = RemoteHosts::new(boasting());
    let alias = Alias::new("test").expect("an alias");
    let page = hosts
        .read_history_at(&alias, Path::new("/srv/repo"), None, None, 50)
        .expect("a history page");
    assert!(page.total() <= 10_000_000, "{}", page.total());
}

/// A helper that answers every request with `answer`, as the JSON it sends.
fn answering(answer: serde_json::Value) -> Arc<dyn Connector> {
    use proofread_remote_protocol::{Hello, RequestFrame, read_frame, write_frame};
    use std::io::Write;
    Arc::new(move |_: &Alias| {
        let answer = answer.clone();
        let (helper_input, app_output) = std::io::pipe().map_err(problem)?;
        let (app_input, mut helper_output) = std::io::pipe().map_err(problem)?;
        std::thread::spawn(move || {
            let mut input = std::io::BufReader::new(helper_input);
            write_frame(&mut helper_output, &Hello::current()).expect("hello");
            read_frame::<Hello>(&mut input).expect("hello back");
            while let Ok(Some(RequestFrame { id, .. })) = read_frame(&mut input) {
                let line = serde_json::json!({ "id": id, "answer": answer });
                if writeln!(helper_output, "{line}").is_err() {
                    break;
                }
            }
        });
        Ok(Channel::new(app_input, app_output))
    })
}

#[test]
fn a_hostile_open_answer_is_unusable_and_its_text_is_bounded() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let path = repository(dir.path(), &["First"]);
    let alias = Alias::new("test").expect("an alias");
    let RepositoryOpen::Ready(summary) = proofread_git::open(&path) else {
        panic!("a repository");
    };
    let summary = serde_json::to_value(&summary).expect("a summary");
    for (field, long) in [("id", "/"), ("path", "/")] {
        let mut hostile = summary.clone();
        hostile[field] = serde_json::json!(format!("{long}{}", "x".repeat(300 * 1024)));
        let hosts = RemoteHosts::new(answering(
            serde_json::json!({ "Open": { "Ready": hostile } }),
        ));
        // As the app names it for this machine.
        let opened = hosts.open(&alias, Path::new("/srv/repo")).on_host("test");
        assert!(
            matches!(opened, RepositoryOpen::Unusable { ref path, .. } if path.as_os_str().len() < 4096),
            "{field}: {:?}",
            opened.summary().map(|s| s.id().as_str().len())
        );
    }
    let reason = "r".repeat(300 * 1024);
    let unusable =
        serde_json::json!({ "Open": { "Unusable": { "path": "/p", "problem": reason } } });
    let RepositoryOpen::Unusable { problem, .. } =
        RemoteHosts::new(answering(unusable)).open(&alias, Path::new("/srv/repo"))
    else {
        panic!("unusable");
    };
    assert!(problem.len() < 2048, "{}", problem.len());
    let refused = serde_json::json!({ "Refused": reason });
    let RepositoryOpen::Unusable { problem, .. } =
        RemoteHosts::new(answering(refused)).open(&alias, Path::new("/srv/repo"))
    else {
        panic!("unusable");
    };
    assert!(problem.len() < 2048, "{}", problem.len());
}

/// The helper binary this checkout builds, built now so it is current.
fn built_helper() -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = std::process::Command::new(cargo)
        .args([
            "build",
            "--locked",
            "-p",
            "proofread-remote",
            "--bin",
            "proofread-remote",
        ])
        .arg("--message-format=json")
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("cargo runs");
    assert!(output.status.success(), "the helper builds");
    // Cargo names each built executable in its messages.
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|message| {
            let executable = message.get("executable")?.as_str()?;
            executable
                .ends_with("/proofread-remote")
                .then(|| PathBuf::from(executable))
        })
        .expect("cargo names the helper it built")
}

/// Over the system's `ssh` to `PROOFREAD_TEST_SSH_HOST` (only ever
/// `localhost`, which shares this disk), with the helper installed first.
#[test]
fn real_ssh_opens_the_repository_and_reads_one_history_page() {
    let Some(host) = std::env::var("PROOFREAD_TEST_SSH_HOST")
        .ok()
        .filter(|host| !host.is_empty())
    else {
        eprintln!("skipped: set PROOFREAD_TEST_SSH_HOST=localhost to run over real ssh");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary folder");
    let path = repository(dir.path(), &["Over ssh, first", "Over ssh, second"]);
    let helper = built_helper();
    let connector = SshConnector::new("ssh", helper);
    let hosts = RemoteHosts::new(Arc::new(connector));
    let alias = Alias::new(&host).expect("an alias");
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        subjects(&hosts, &alias, &path)
    }));
    drop(hosts);
    // The connector installed the helper into this machine's own cache (it is
    // `localhost`); only that folder is removed (U12).
    let home = std::env::var_os("HOME").expect("a home");
    std::fs::remove_dir_all(Path::new(&home).join(".cache/proofread/remote")).ok();
    let read = read.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    println!("history over ssh {host}: {read:?}");
    assert_eq!(read, ["Over ssh, second", "Over ssh, first"]);
}
