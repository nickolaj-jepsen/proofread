use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::RepositoryId;
use crate::navigation;
use crate::open::open_repository;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const STDERR_KEPT: usize = 8 * 1024;
const ERROR_SHOWN: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FetchSummary {
    remotes: Vec<String>,
    updated: usize,
    added: usize,
    removed: usize,
}

impl FetchSummary {
    pub fn remotes(&self) -> &[String] {
        &self.remotes
    }

    pub fn updated(&self) -> usize {
        self.updated
    }

    pub fn added(&self) -> usize {
        self.added
    }

    pub fn removed(&self) -> usize {
        self.removed
    }

    pub fn is_up_to_date(&self) -> bool {
        !self.changed()
    }

    pub fn changed(&self) -> bool {
        self.added > 0 || self.updated > 0 || self.removed > 0
    }

    pub fn describe(&self) -> String {
        let scope = match self.remotes.as_slice() {
            [only] => format!("Fetched {only}"),
            [] => "Fetched remotes".to_owned(),
            many => format!("Fetched {} remotes", many.len()),
        };
        if self.is_up_to_date() {
            return format!("{scope}: already up to date.");
        }
        let mut parts = Vec::new();
        if self.added > 0 {
            parts.push(match self.added {
                1 => "1 new branch".to_owned(),
                count => format!("{count} new branches"),
            });
        }
        if self.updated > 0 {
            parts.push(format!("{} updated", self.updated));
        }
        if self.removed > 0 {
            parts.push(format!("{} removed", self.removed));
        }
        format!("{scope}: {}.", parts.join(", "))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum FetchOutcome {
    Fetched(FetchSummary),
    Refused {
        reason: String,
    },
    Failed {
        reason: String,
        summary: Option<FetchSummary>,
    },
    Cancelled {
        summary: Option<FetchSummary>,
    },
}

impl FetchOutcome {
    pub fn changed(&self) -> bool {
        match self {
            Self::Fetched(summary) => summary.changed(),
            Self::Failed { summary, .. } | Self::Cancelled { summary } => {
                summary.as_ref().is_some_and(FetchSummary::changed)
            }
            Self::Refused { .. } => false,
        }
    }

    pub fn notice(&self) -> (String, bool) {
        match self {
            Self::Fetched(summary) => (summary.describe(), false),
            Self::Refused { reason } => (reason.clone(), true),
            Self::Failed { reason, summary } => {
                let message = match summary.as_ref().filter(|summary| summary.changed()) {
                    Some(summary) => format!("{reason} ({})", summary.describe()),
                    None => reason.clone(),
                };
                (message, true)
            }
            Self::Cancelled { summary } => {
                let message = match summary.as_ref().filter(|summary| summary.changed()) {
                    Some(summary) => format!("Fetch cancelled. {}", summary.describe()),
                    None => "Fetch cancelled.".to_owned(),
                };
                (message, false)
            }
        }
    }
}

pub fn fetch_repository(path: &Path, remote: Option<&str>, cancel: &AtomicBool) -> FetchOutcome {
    fetch_repository_checked(path, None, remote, cancel)
}

pub fn fetch_repository_checked(
    path: &Path,
    expected: Option<&RepositoryId>,
    remote: Option<&str>,
    cancel: &AtomicBool,
) -> FetchOutcome {
    fetch_repository_within(path, expected, remote, cancel, DEFAULT_TIMEOUT)
}

pub(crate) fn fetch_repository_within(
    path: &Path,
    expected: Option<&RepositoryId>,
    remote: Option<&str>,
    cancel: &AtomicBool,
    timeout: Duration,
) -> FetchOutcome {
    fetch_with_program(&git_program(), path, expected, remote, cancel, timeout)
}

pub(crate) fn git_program() -> OsString {
    std::env::var_os("PROOFREAD_GIT")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "git".into())
}

fn fetch_with_program(
    program: &OsStr,
    path: &Path,
    expected: Option<&RepositoryId>,
    remote: Option<&str>,
    cancel: &AtomicBool,
    timeout: Duration,
) -> FetchOutcome {
    let repository = match open_repository(path) {
        Ok(repository) => repository,
        Err(problem) => {
            return FetchOutcome::Refused {
                reason: format!(
                    "This repository could not be opened to fetch: {}",
                    problem.message()
                ),
            };
        }
    };
    if let Some(expected) = expected
        && navigation::repository_id(&repository) != *expected
    {
        return FetchOutcome::Refused {
            reason: "This directory now belongs to a different repository. Nothing was fetched."
                .to_owned(),
        };
    }
    let configured = configured_remotes(&repository);
    if configured.is_empty() {
        return FetchOutcome::Refused {
            reason: "This repository has no remotes to fetch from.".to_owned(),
        };
    }
    let target_remotes = match remote {
        Some(name) => {
            if name.is_empty()
                || name.starts_with('-')
                || name.chars().any(char::is_control)
                || !configured.iter().any(|known| known == name)
            {
                return FetchOutcome::Refused {
                    reason: format!(
                        "`{name}` is not a configured remote for this repository. Nothing was fetched."
                    ),
                };
            }
            vec![name.to_owned()]
        }
        None => configured,
    };
    if cancel.load(Ordering::Relaxed) {
        return FetchOutcome::Cancelled { summary: None };
    }
    let before = remote_refs(&repository, remote);
    drop(repository);

    let mut command = Command::new(program);
    command.arg("-C").arg(path).args([
        "-c",
        "gc.auto=0",
        "-c",
        "credential.interactive=never",
        "fetch",
        "--no-recurse-submodules",
    ]);
    match remote {
        Some(name) => {
            command.arg("--").arg(name);
        }
        None => {
            command.arg("--all");
        }
    }

    let ran = run_git(&mut command, cancel, timeout);
    let summary = open_repository(path)
        .ok()
        .map(|repo| summarize_refs(target_remotes, &before, &remote_refs(&repo, remote)));
    match ran {
        GitRun::Done => FetchOutcome::Fetched(summary.unwrap_or(FetchSummary {
            remotes: Vec::new(),
            updated: 0,
            added: 0,
            removed: 0,
        })),
        GitRun::Failed(reason) => FetchOutcome::Failed {
            reason,
            summary: summary.filter(FetchSummary::changed),
        },
        GitRun::Cancelled => FetchOutcome::Cancelled {
            summary: summary.filter(FetchSummary::changed),
        },
    }
}

pub(crate) enum GitRun {
    Done,
    Failed(String),
    Cancelled,
}

/// Runs a fetch, which asks nothing in a terminal.
pub(crate) fn run_git(command: &mut Command, cancel: &AtomicBool, timeout: Duration) -> GitRun {
    run(command, cancel, timeout, |child| {
        child.kill().ok();
    })
}

/// As [`run_git`], but nothing that Git started goes on when it is stopped.
pub(crate) fn run_git_and_its_own(
    command: &mut Command,
    cancel: &AtomicBool,
    timeout: Duration,
) -> GitRun {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        std::os::unix::process::CommandExt::process_group(command, 0);
        run(command, cancel, timeout, |child| {
            kill_process_group(Pid::from_child(child), Signal::KILL).ok();
        })
    }
    // Windows has no process groups to signal: taskkill ends the tree of
    // processes that Git started, and Git itself if it is left.
    #[cfg(windows)]
    run(command, cancel, timeout, |child| {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut taskkill = Command::new("taskkill");
        taskkill
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        std::os::windows::process::CommandExt::creation_flags(&mut taskkill, CREATE_NO_WINDOW);
        if !taskkill.status().is_ok_and(|status| status.success()) {
            child.kill().ok();
        }
    })
}

fn run(
    command: &mut Command,
    cancel: &AtomicBool,
    timeout: Duration,
    stop: fn(&mut Child),
) -> GitRun {
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return GitRun::Failed(format!("`git` could not be started: {error}.")),
    };
    let stderr = Arc::new(Mutex::new(String::new()));
    let stderr_reader = child.stderr.take().map(|mut pipe| {
        let kept = Arc::clone(&stderr);
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 1024];
            while let Ok(read) = pipe.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                let mut kept = kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if kept.len() < STDERR_KEPT {
                    let room = STDERR_KEPT - kept.len();
                    let chunk = String::from_utf8_lossy(&buffer[..read]);
                    kept.push_str(truncate_utf8(&chunk, room));
                }
            }
        })
    });

    let deadline = Instant::now() + timeout;
    let wait_result = wait_child(&mut child, cancel, deadline, stop);
    if matches!(wait_result, WaitResult::Exited(_))
        && let Some(handle) = stderr_reader
    {
        handle.join().ok();
    }
    let said = stderr
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();

    match wait_result {
        WaitResult::Exited(status) if status.success() => GitRun::Done,
        WaitResult::Exited(status) => GitRun::Failed(classify_failure(&said, status.code())),
        WaitResult::Cancelled => GitRun::Cancelled,
        WaitResult::TimedOut => GitRun::Failed(format!(
            "Fetch timed out after {} seconds.",
            timeout.as_secs_f32().ceil()
        )),
        WaitResult::Error(error) => {
            GitRun::Failed(format!("Fetch failed while waiting for git: {error}."))
        }
    }
}

enum WaitResult {
    Exited(std::process::ExitStatus),
    Cancelled,
    TimedOut,
    Error(std::io::Error),
}

fn wait_child(
    child: &mut Child,
    cancel: &AtomicBool,
    deadline: Instant,
    stop: fn(&mut Child),
) -> WaitResult {
    loop {
        if cancel.load(Ordering::Relaxed) {
            stop(child);
            child.wait().ok();
            return WaitResult::Cancelled;
        }
        match child.try_wait() {
            Ok(Some(status)) => return WaitResult::Exited(status),
            Ok(None) => {}
            Err(error) => {
                stop(child);
                child.wait().ok();
                return WaitResult::Error(error);
            }
        }
        if Instant::now() >= deadline {
            stop(child);
            child.wait().ok();
            return WaitResult::TimedOut;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn configured_remotes(repository: &git2::Repository) -> Vec<String> {
    let Ok(names) = repository.remotes() else {
        return Vec::new();
    };
    let mut remotes: Vec<String> = names
        .iter()
        .flatten()
        .flatten()
        .map(str::to_owned)
        .collect();
    remotes.sort();
    remotes.dedup();
    remotes
}

fn remote_refs(repository: &git2::Repository, only: Option<&str>) -> BTreeMap<String, git2::Oid> {
    let prefix = match only {
        Some(name) => format!("refs/remotes/{name}/"),
        None => "refs/remotes/".to_owned(),
    };
    let mut refs = BTreeMap::new();
    let Ok(iter) = repository.references() else {
        return refs;
    };
    for reference in iter.flatten() {
        let Ok(name) = reference.name() else {
            continue;
        };
        if !name.starts_with(&prefix) || name.ends_with("/HEAD") {
            continue;
        }
        if let Some(oid) = reference.target() {
            refs.insert(name.to_owned(), oid);
        }
    }
    refs
}

fn summarize_refs(
    remotes: Vec<String>,
    before: &BTreeMap<String, git2::Oid>,
    after: &BTreeMap<String, git2::Oid>,
) -> FetchSummary {
    let mut added = 0;
    let mut updated = 0;
    let mut removed = 0;
    for (name, oid) in after {
        match before.get(name) {
            None => added += 1,
            Some(previous) if previous != oid => updated += 1,
            Some(_) => {}
        }
    }
    for name in before.keys() {
        if !after.contains_key(name) {
            removed += 1;
        }
    }
    FetchSummary {
        remotes,
        updated,
        added,
        removed,
    }
}

fn classify_failure(stderr: &str, code: Option<i32>) -> String {
    let trimmed = stderr.trim();
    let lower = trimmed.to_ascii_lowercase();
    let auth_signs = [
        "permission denied",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "authentication failed",
        "host key verification failed",
        "remote host identification has changed",
        "passphrase",
        "no more authentication methods",
    ];
    if auth_signs.iter().any(|sign| lower.contains(sign)) {
        return "Authentication failed. Run `git fetch` in a terminal to unlock your key or sign in, then try again.".to_owned();
    }
    if !trimmed.is_empty() {
        return format!(
            "Fetch failed: {}",
            truncate_with_ellipsis(trimmed, ERROR_SHOWN)
        );
    }
    match code {
        Some(code) => format!("Fetch failed (git exited with code {code})."),
        None => "Fetch failed.".to_owned(),
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn truncate_with_ellipsis(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut out = truncate_utf8(text, max_bytes).to_owned();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn signature(seconds: i64) -> git2::Signature<'static> {
        git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(seconds, 0),
        )
        .expect("a signature")
    }

    fn init_bare_with_commit(dir: &Path, branch: &str, file: &str, text: &str) -> git2::Oid {
        let repo = git2::Repository::init_bare(dir).expect("a bare repository");
        let blob = repo.blob(text.as_bytes()).expect("a blob");
        let mut builder = repo.treebuilder(None).expect("a tree builder");
        builder
            .insert(file, blob, git2::FileMode::Blob.into())
            .expect("insert file");
        let tree = repo
            .find_tree(builder.write().expect("write tree"))
            .expect("tree");
        let oid = repo
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature(1_700_000_000),
                &signature(1_700_000_000),
                "Initial commit",
                &tree,
                &[],
            )
            .expect("commit");
        repo.set_head(&format!("refs/heads/{branch}"))
            .expect("set head");
        oid
    }

    fn commit_on_bare(
        dir: &Path,
        branch: &str,
        file: &str,
        text: &str,
        message: &str,
        seconds: i64,
    ) -> git2::Oid {
        let repo = git2::Repository::open_bare(dir).expect("open bare");
        let parent = repo
            .find_reference(&format!("refs/heads/{branch}"))
            .and_then(|reference| reference.peel_to_commit())
            .ok();
        let parent_tree = parent.as_ref().and_then(|commit| commit.tree().ok());
        let mut builder = repo
            .treebuilder(parent_tree.as_ref())
            .expect("tree builder");
        let blob = repo.blob(text.as_bytes()).expect("blob");
        builder
            .insert(file, blob, git2::FileMode::Blob.into())
            .expect("insert");
        let tree = repo
            .find_tree(builder.write().expect("write tree"))
            .expect("tree");
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        repo.commit(
            Some(&format!("refs/heads/{branch}")),
            &signature(seconds),
            &signature(seconds),
            message,
            &tree,
            &parents,
        )
        .expect("commit")
    }

    fn clone_bare(remote_dir: &Path, work_dir: &Path) {
        let status = Command::new("git")
            .args(["clone", &file_url(remote_dir)])
            .arg(work_dir)
            .status()
            .expect("run git clone");
        assert!(status.success(), "git clone succeeds");
    }

    fn file_url(path: &Path) -> String {
        format!("file://{}", path.display())
    }

    #[test]
    fn fetches_new_commits_and_branches_and_reports_up_to_date() {
        let remote = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        init_bare_with_commit(remote.path(), "main", "a.txt", "one\n");
        let work = local.path().join("repo");
        clone_bare(remote.path(), &work);

        let second = commit_on_bare(
            remote.path(),
            "main",
            "a.txt",
            "two\n",
            "Second",
            1_700_000_060,
        );
        let topic = commit_on_bare(
            remote.path(),
            "topic",
            "topic.txt",
            "topic\n",
            "Topic",
            1_700_000_120,
        );

        let cancel = AtomicBool::new(false);
        let FetchOutcome::Fetched(summary) = fetch_repository(&work, None, &cancel) else {
            panic!("expected fetch to succeed");
        };
        assert_eq!(summary.remotes(), ["origin"]);
        assert_eq!(summary.added(), 1);
        assert_eq!(summary.updated(), 1);
        assert_eq!(summary.removed(), 0);
        assert_eq!(
            summary.describe(),
            "Fetched origin: 1 new branch, 1 updated."
        );

        let repo = git2::Repository::open(&work).unwrap();
        assert_eq!(
            repo.find_reference("refs/remotes/origin/main")
                .unwrap()
                .target(),
            Some(second)
        );
        assert_eq!(
            repo.find_reference("refs/remotes/origin/topic")
                .unwrap()
                .target(),
            Some(topic)
        );

        let FetchOutcome::Fetched(again) = fetch_repository(&work, None, &cancel) else {
            panic!("expected second fetch to succeed");
        };
        assert!(again.is_up_to_date());
        assert_eq!(again.describe(), "Fetched origin: already up to date.");
    }

    #[test]
    fn single_remote_fetch_only_updates_the_requested_remote() {
        let origin = tempfile::tempdir().unwrap();
        let upstream = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let base = init_bare_with_commit(origin.path(), "main", "a.txt", "one\n");
        init_bare_with_commit(upstream.path(), "main", "b.txt", "up\n");
        let work = local.path().join("repo");
        clone_bare(origin.path(), &work);
        git2::Repository::open(&work)
            .unwrap()
            .remote("upstream", &file_url(upstream.path()))
            .unwrap();

        let new_origin = commit_on_bare(
            origin.path(),
            "main",
            "a.txt",
            "two\n",
            "Origin move",
            1_700_000_060,
        );
        commit_on_bare(
            upstream.path(),
            "main",
            "b.txt",
            "up2\n",
            "Upstream move",
            1_700_000_060,
        );

        let cancel = AtomicBool::new(false);
        let FetchOutcome::Fetched(summary) = fetch_repository(&work, Some("origin"), &cancel)
        else {
            panic!("expected origin fetch to succeed");
        };
        assert_eq!(summary.remotes(), ["origin"]);
        assert_eq!(summary.updated(), 1);
        assert_eq!(summary.added(), 0);
        let repo = git2::Repository::open(&work).unwrap();
        assert_eq!(
            repo.find_reference("refs/remotes/origin/main")
                .unwrap()
                .target(),
            Some(new_origin)
        );
        assert_ne!(
            repo.find_reference("refs/remotes/origin/main")
                .unwrap()
                .target(),
            Some(base)
        );
        assert!(repo.find_reference("refs/remotes/upstream/main").is_err());

        let FetchOutcome::Fetched(all) = fetch_repository(&work, None, &cancel) else {
            panic!("expected all fetch to succeed");
        };
        assert_eq!(all.remotes(), ["origin", "upstream"]);
        assert_eq!(all.added(), 1);
        assert_eq!(all.updated(), 0);
    }

    #[test]
    fn detects_rewritten_branch_and_respects_fetch_prune() {
        let remote = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let initial = init_bare_with_commit(remote.path(), "main", "a.txt", "one\n");
        let topic = commit_on_bare(
            remote.path(),
            "topic",
            "t.txt",
            "t\n",
            "Topic",
            1_700_000_060,
        );
        let work = local.path().join("repo");
        clone_bare(remote.path(), &work);

        // Rewrite main on bare remote (non-fast-forward).
        let bare = git2::Repository::open_bare(remote.path()).unwrap();
        let blob = bare.blob(b"rewritten\n").unwrap();
        let mut builder = bare.treebuilder(None).unwrap();
        builder
            .insert("a.txt", blob, git2::FileMode::Blob.into())
            .unwrap();
        let tree = bare.find_tree(builder.write().unwrap()).unwrap();
        let rewritten = bare
            .commit(
                None,
                &signature(1_700_000_120),
                &signature(1_700_000_120),
                "Rewrite",
                &tree,
                &[],
            )
            .unwrap();
        bare.reference("refs/heads/main", rewritten, true, "force push")
            .unwrap();
        bare.find_reference("refs/heads/topic")
            .unwrap()
            .delete()
            .unwrap();

        let repo = git2::Repository::open(&work).unwrap();
        repo.config()
            .unwrap()
            .set_bool("fetch.prune", true)
            .unwrap();

        let cancel = AtomicBool::new(false);
        let FetchOutcome::Fetched(summary) = fetch_repository(&work, None, &cancel) else {
            panic!("expected fetch to succeed");
        };
        assert_ne!(initial, rewritten);
        assert_ne!(topic, rewritten);
        assert_eq!(summary.updated(), 1);
        assert_eq!(summary.removed(), 1);
        assert_eq!(summary.added(), 0);
        assert!(repo.find_reference("refs/remotes/origin/topic").is_err());
    }

    #[test]
    fn refuses_missing_unknown_flag_like_or_mismatched_repository() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        let cancel = AtomicBool::new(false);

        assert!(matches!(
            fetch_repository(dir.path(), None, &cancel),
            FetchOutcome::Refused { .. }
        ));

        repo.remote("origin", "file:///nonexistent/repo").unwrap();
        for bad in ["--all", "-u", "upstream", ""] {
            assert!(
                matches!(
                    fetch_repository(dir.path(), Some(bad), &cancel),
                    FetchOutcome::Refused { .. }
                ),
                "{bad:?}"
            );
        }

        let wrong_id = RepositoryId::new("/some/other/repo/.git");
        assert!(matches!(
            fetch_repository_checked(dir.path(), Some(&wrong_id), None, &cancel),
            FetchOutcome::Refused { .. }
        ));
    }

    #[test]
    fn unreachable_remote_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.remote("origin", "file:///definitely/missing/proofread-repo.git")
            .unwrap();
        let cancel = AtomicBool::new(false);
        let outcome = fetch_repository(dir.path(), None, &cancel);
        assert!(
            matches!(outcome, FetchOutcome::Failed { .. }),
            "{outcome:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_stops_a_slow_fetch_promptly() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.remote("origin", "file:///does/not/matter").unwrap();
        let script = dir.path().join("slow-git.sh");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let path: PathBuf = dir.path().to_path_buf();
        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            fetch_with_program(
                script.as_os_str(),
                &path,
                None,
                None,
                &flag,
                Duration::from_secs(10),
            )
        });
        std::thread::sleep(Duration::from_millis(100));
        cancel.store(true, Ordering::Relaxed);
        let outcome = handle.join().unwrap();
        assert!(
            matches!(outcome, FetchOutcome::Cancelled { .. }),
            "{outcome:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn classifies_authentication_errors() {
        for message in [
            "fatal: could not read Username for 'https://example.com': terminal prompts disabled",
            "git@github.com: Permission denied (publickey).",
            "Host key verification failed.",
            "Enter passphrase for key '/home/user/.ssh/id_ed25519':",
        ] {
            let reason = classify_failure(message, Some(128));
            assert!(reason.contains("Authentication failed"), "{reason}");
            assert!(reason.contains("git fetch"), "{reason}");
        }
        assert_eq!(
            classify_failure("fatal: unable to access", Some(128)),
            "Fetch failed: fatal: unable to access"
        );
        assert_eq!(
            classify_failure("", Some(128)),
            "Fetch failed (git exited with code 128)."
        );
    }
}
