use std::path::{Path, PathBuf};
use std::sync::Arc;

mod common;

use common::built_helper;
use proofread_git::RepositoryOpen;
use proofread_remote_client::{Alias, Channel, Connector, RemoteHosts, SshConnector};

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
    // `localhost`); only that folder is removed.
    let home = std::env::var_os("HOME").expect("a home");
    std::fs::remove_dir_all(Path::new(&home).join(".cache/proofread/remote")).ok();
    let read = read.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    println!("history over ssh {host}: {read:?}");
    assert_eq!(read, ["Over ssh, second", "Over ssh, first"]);
}

/// A repository with `First` and `Second` on `refs/heads/main` and a `Side`
/// commit on `refs/heads/side`: the ids of each, oldest first.
fn branched(dir: &Path) -> (PathBuf, String, String, String) {
    let path = dir.join("branched");
    let repository = git2::Repository::init(&path).expect("a new repository");
    let author = git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1_700_000_000, 0))
        .expect("a signature");
    let commit = |subject: &str, parent: Option<git2::Oid>, update: &str| {
        let mut index = repository.index().expect("the index");
        let tree = repository
            .find_tree(index.write_tree().expect("an empty tree"))
            .expect("the tree");
        let parent = parent.map(|id| repository.find_commit(id).expect("the parent"));
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        repository
            .commit(Some(update), &author, &author, subject, &tree, &parents)
            .expect("commit")
            .to_string()
    };
    let first = commit("First", None, "refs/heads/main");
    let second = commit(
        "Second",
        git2::Oid::from_str(&first).ok(),
        "refs/heads/main",
    );
    let side = commit("Side", git2::Oid::from_str(&first).ok(), "refs/heads/side");
    repository
        .set_head("refs/heads/main")
        .expect("the main line is checked out");
    (path, first, second, side)
}

fn subjects_of(page: &proofread_git::HistoryPage) -> Vec<String> {
    page.entries()
        .iter()
        .map(|entry| entry.subject().to_owned())
        .collect()
}

#[test]
fn a_scoped_history_read_carries_hidden_refs_and_the_new_reads_answer() {
    use proofread_git::{HiddenRefs, HistoryScope};

    let dir = tempfile::tempdir().expect("a temporary folder");
    let (path, first, second, side) = branched(dir.path());
    let hosts = RemoteHosts::new(in_process());
    let alias = Alias::new("test").expect("an alias");
    let opened = hosts.open(&alias, &path);
    assert!(matches!(opened, RepositoryOpen::Ready(_)), "{opened:?}");

    let visible = hosts
        .read_history_scoped(
            &alias,
            &path,
            HistoryScope::Visible {
                hidden: &HiddenRefs::new(),
            },
            None,
            50,
        )
        .expect("a visible page");
    assert_eq!(visible.total(), 3, "every tip is walked");
    assert!(!visible.has_more());
    let subjects = subjects_of(&visible);
    assert!(subjects.contains(&"Side".to_owned()), "{subjects:?}");
    assert!(
        visible
            .ref_tips()
            .iter()
            .any(|tip| tip.name() == "refs/heads/side"),
        "the refs are read whatever is hidden"
    );

    let hidden = HiddenRefs::from_parts(["refs/heads/side".to_owned()], []);
    let page = hosts
        .read_history_scoped(
            &alias,
            &path,
            HistoryScope::Visible { hidden: &hidden },
            None,
            50,
        )
        .expect("a page with one branch hidden");
    let subjects = subjects_of(&page);
    assert_eq!(subjects, ["Second", "First"]);
    assert!(
        page.ref_tips()
            .iter()
            .any(|tip| tip.name() == "refs/heads/side")
    );

    let side_page = hosts
        .read_history_scoped(&alias, &path, HistoryScope::Ref("refs/heads/side"), None, 1)
        .expect("the side branch's first page");
    assert_eq!(subjects_of(&side_page), ["Side"]);
    assert!(side_page.has_more(), "the branch has its root below");
    let cursor = side_page.entries()[0].oid().to_owned();
    let next = hosts
        .read_history_scoped(
            &alias,
            &path,
            HistoryScope::Ref("refs/heads/side"),
            Some(&cursor),
            1,
        )
        .expect("the side branch's second page");
    assert_eq!(subjects_of(&next), ["First"]);
    assert!(!next.has_more());

    let search = proofread_git::HistorySearch::new("s -on:side", 1_700_000_100, 0);
    let first_part = hosts
        .search_history(
            &alias,
            &path,
            HistoryScope::Visible { hidden: &hidden },
            &search,
            None,
            1,
        )
        .expect("the first part of a search");
    assert_eq!((first_part.searched(), first_part.total()), (1, 2));
    let found: Vec<&str> = first_part
        .matches()
        .iter()
        .map(|found| found.entry().subject())
        .collect();
    assert_eq!(found, ["Second"]);
    let last_part = hosts
        .search_history(
            &alias,
            &path,
            HistoryScope::Visible { hidden: &hidden },
            &search,
            first_part.next(),
            1,
        )
        .expect("the last part of a search");
    assert!(
        last_part.matches().is_empty(),
        "the root is on the side branch too"
    );
    assert_eq!((last_part.searched(), last_part.next()), (2, None));
    let on_one = hosts
        .search_history(
            &alias,
            &path,
            HistoryScope::Ref("refs/heads/side"),
            &proofread_git::HistorySearch::new("side", 1_700_000_100, 0),
            None,
            50,
        )
        .expect("a search of one ref");
    assert_eq!(on_one.matches().len(), 1);
    assert_eq!(on_one.matches()[0].subject().first(), Some(&(0..4)));

    let old = hosts
        .read_history_at(&alias, &path, None, None, 50)
        .expect("the default history");
    assert_eq!(old.total(), 3);
    let one = hosts
        .read_history_at(&alias, &path, Some("refs/heads/side"), None, 50)
        .expect("one ref's history");
    assert_eq!(subjects_of(&one), ["Side", "First"]);

    let newer = hosts
        .read_new_since(&alias, &path, &first, &second)
        .expect("the commits the tip gained");
    assert_eq!((newer.count(), newer.rewritten()), (1, false));
    let rewritten = hosts
        .read_new_since(&alias, &path, &side, &second)
        .expect("a rewritten branch");
    assert!(rewritten.rewritten(), "{rewritten:?}");
    assert!(
        hosts
            .read_new_since(&alias, &path, "not-an-id", &second)
            .is_err(),
        "a ref that is not a commit id is a problem, not a count of zero"
    );

    assert_eq!(
        hosts
            .commits_between(&alias, &path, &first, &second)
            .expect("a count between the two"),
        1
    );
    assert_eq!(
        hosts
            .commits_between(&alias, &path, &second, &second)
            .expect("no commit between a tip and itself"),
        0
    );
    assert!(
        hosts
            .commits_between(&alias, &path, "not-an-id", &second)
            .is_err()
    );

    let tips = visible.ref_tips().to_vec();
    let main = tips
        .iter()
        .find(|tip| tip.name() == "refs/heads/main")
        .expect("the main branch");
    let holding = hosts
        .read_commit_holding(&alias, &path, &second, &tips, Some(main))
        .expect("which branches hold the commit");
    assert_eq!(holding.first_parent(), Some(first.as_str()));
    assert!(holding.on_default());
    let holders: Vec<&str> = holding
        .holders()
        .iter()
        .map(|holder| holder.name())
        .collect();
    assert_eq!(holders, ["refs/heads/main"]);
    assert_eq!(holding.holders()[0].to_tip(), Some(1));
    assert!(
        hosts
            .read_commit_holding(&alias, &path, "0".repeat(40).as_str(), &tips, None)
            .is_err(),
        "a commit this repository does not have is a problem"
    );
}

/// A helper that answers holding requests itself, recording how many branches
/// each request named and failing every request `fail_from` on.
fn holding_helper(
    sizes: std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
    fail_from: Option<usize>,
    extra_holder: bool,
) -> Arc<dyn Connector> {
    use proofread_remote_protocol::{Hello, RequestFrame, read_frame, write_frame};
    use std::io::Write as _;
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    Arc::new(move |_: &Alias| {
        let sizes = std::sync::Arc::clone(&sizes);
        let seen = std::sync::Arc::clone(&seen);
        let (helper_input, app_output) = std::io::pipe().map_err(problem)?;
        let (app_input, mut helper_output) = std::io::pipe().map_err(problem)?;
        std::thread::spawn(move || {
            let mut input = std::io::BufReader::new(helper_input);
            write_frame(&mut helper_output, &Hello::current()).expect("hello");
            read_frame::<Hello>(&mut input).expect("hello back");
            while let Ok(Some(RequestFrame { id, request })) = read_frame(&mut input) {
                let count = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let answer = match request {
                    proofread_remote_protocol::Request::CommitHolding { branches, .. } => {
                        sizes.lock().expect("the sizes").push(branches.len());
                        if fail_from.is_some_and(|from| count >= from) {
                            serde_json::json!({"CommitHolding": {"Err": "the graph was lost"}})
                        } else {
                            // A peer that claims every branch holds it, with a
                            // count it made up, and one branch nobody asked
                            // about.
                            let holder = |name: &str| {
                                serde_json::json!({
                                    "name": name, "merge_base": null,
                                    "to_tip": 999_999_999, "up_to_here": null, "whole": null,
                                })
                            };
                            let mut holders: Vec<_> =
                                branches.iter().map(|tip| holder(tip.name())).collect();
                            if extra_holder {
                                holders.push(holder("refs/heads/not-asked"));
                            }
                            serde_json::json!({"CommitHolding": {"Ok": {
                                "first_parent": "1".repeat(40),
                                "on_default": false,
                                "holders": holders,
                            }}})
                        }
                    }
                    _ => serde_json::json!({"Refused": "another question"}),
                };
                let line = serde_json::json!({ "id": id, "answer": answer });
                if writeln!(helper_output, "{line}").is_err() {
                    break;
                }
            }
        });
        Ok(Channel::new(app_input, app_output))
    })
}

fn tips(count: usize) -> Vec<proofread_git::RefTip> {
    (0..count)
        .map(|index| {
            serde_json::from_value(serde_json::json!({
                "name": format!("refs/heads/branch-{index:04}"),
                "kind": "LocalBranch",
                "oid": "a".repeat(40),
            }))
            .expect("a branch tip")
        })
        .collect()
}

#[test]
fn a_new_since_count_a_host_made_up_is_bounded_and_a_problem_still_reads() {
    let alias = Alias::new("test").expect("an alias");
    let boasting = serde_json::json!({
        "NewSince": {"Ok": {"count": usize::MAX, "rewritten": true}}
    });
    let newer = RemoteHosts::new(answering(boasting))
        .read_new_since(
            &alias,
            Path::new("/srv/repo"),
            &"a".repeat(40),
            &"b".repeat(40),
        )
        .expect("a count");
    assert_eq!(newer.count(), 10_000_000);
    assert!(
        newer.rewritten(),
        "the host's own answer to a rewrite is kept"
    );

    let failed = serde_json::json!({"NewSince": {"Err": "the branch is gone"}});
    let problem = RemoteHosts::new(answering(failed))
        .read_new_since(
            &alias,
            Path::new("/srv/repo"),
            &"a".repeat(40),
            &"b".repeat(40),
        )
        .expect_err("the read failed");
    assert!(problem.message().contains("branch is gone"), "{problem:?}");
}

#[test]
fn a_commit_holding_is_asked_in_batches_and_its_answer_cut_to_what_was_asked() {
    let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let hosts = RemoteHosts::new(holding_helper(std::sync::Arc::clone(&sizes), None, true));
    let alias = Alias::new("test").expect("an alias");
    let branches = tips(300);
    let holding = hosts
        .read_commit_holding(
            &alias,
            Path::new("/srv/repo"),
            &"a".repeat(40),
            &branches,
            None,
        )
        .expect("a holding");
    let asked = sizes.lock().expect("the sizes").clone();
    assert_eq!(asked, [256, 44], "one request per batch of branches");
    let names: Vec<&str> = holding
        .holders()
        .iter()
        .map(|holder| holder.name())
        .collect();
    let expected: Vec<&str> = branches.iter().map(|tip| tip.name()).collect();
    assert_eq!(names, expected, "the order asked is the order answered");
    assert!(
        holding
            .holders()
            .iter()
            .all(|holder| holder.to_tip() == Some(10_000_000)),
        "a count a peer made up is bounded"
    );
    assert_eq!(holding.first_parent(), Some("1".repeat(40).as_str()));
    assert!(!holding.on_default());
}

#[test]
fn a_holding_batch_that_fails_fails_the_read_instead_of_claiming_the_rest() {
    let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let hosts = RemoteHosts::new(holding_helper(sizes, Some(1), false));
    let alias = Alias::new("test").expect("an alias");
    let problem = hosts
        .read_commit_holding(
            &alias,
            Path::new("/srv/repo"),
            &"a".repeat(40),
            &tips(300),
            None,
        )
        .expect_err("the second batch could not be read");
    assert!(
        problem.message().contains("the graph was lost"),
        "{problem:?}"
    );
}

#[test]
fn a_holding_read_with_no_branch_still_names_the_commits_parent() {
    let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let hosts = RemoteHosts::new(holding_helper(std::sync::Arc::clone(&sizes), None, false));
    let alias = Alias::new("test").expect("an alias");
    let holding = hosts
        .read_commit_holding(&alias, Path::new("/srv/repo"), &"a".repeat(40), &[], None)
        .expect("a holding");
    assert_eq!(sizes.lock().expect("the sizes").clone(), [0]);
    assert!(holding.holders().is_empty());
    assert_eq!(holding.first_parent(), Some("1".repeat(40).as_str()));
}
