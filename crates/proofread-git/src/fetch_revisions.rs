//! Commits of a repository that is nowhere on this machine, such as those of a
//! pull request, fetched into a store of Proofread's own.
//!
//! What is fetched is held by a reference, `refs/proofread/<when>/<commit>`,
//! made only when all of the commit is there. The object alone says nothing: a
//! fetch that was stopped can leave a commit without its files.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use git2::Oid;

use crate::copies::open_to_lock;
use crate::fetch::{GitRun, git_program, run_git, run_git_and_its_own};
use crate::problem::Problem;
use crate::remotes::without_credentials;
use crate::revision::{full_id, private_folders};

const TIMEOUT: Duration = Duration::from_secs(300);
const CLEAN_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// When more commits than `MOST_HELD` are held, all but the newest `KEPT` go,
/// so that not every fetch has to clean up.
const KEPT: usize = 32;
const MOST_HELD: usize = 48;

const HELD: &str = "refs/proofread/";

const MAX_ADDRESS_BYTES: usize = 2048;

/// Fetches these commits, without their history, into `store`, a bare
/// repository that is made when it is missing. Those it holds are not fetched
/// again. Older ones are deleted in time, so ask again before each use.
///
/// Give each remote repository a store of its own: Git tells the server the ids
/// of the commits that the store has.
pub fn fetch_revisions(
    store: &Path,
    address: &str,
    commits: &[&str],
    cancel: &AtomicBool,
) -> Result<(), Problem> {
    if !is_allowed(address) {
        return Err(Problem::new(format!(
            "{} is not an https or ssh address, so nothing was fetched from it.",
            without_credentials(address)
        )));
    }
    Fetch {
        program: &git_program(),
        protocols: "https:ssh",
        timeout: TIMEOUT,
        kept: KEPT,
        most_held: MOST_HELD,
    }
    .run(store, address, commits, cancel)
}

struct Fetch<'a> {
    program: &'a OsStr,
    /// Those Git may use, wherever the user's configuration or a server sends
    /// it. The tests use `file`.
    protocols: &'a str,
    timeout: Duration,
    kept: usize,
    most_held: usize,
}

impl Fetch<'_> {
    fn run(
        &self,
        store: &Path,
        address: &str,
        commits: &[&str],
        cancel: &AtomicBool,
    ) -> Result<(), Problem> {
        let mut wanted = Vec::new();
        for commit in commits {
            let id = full_id(commit)?;
            if !wanted.contains(&id) {
                wanted.push(id);
            }
        }
        if wanted.is_empty() {
            return Ok(());
        }
        let _alone = make_and_lock(store, cancel, Instant::now() + self.timeout)?;
        let repository = open_store(store)?;
        let held = Held::read(&repository)?;
        let when = held.next();
        let (there, missing): (Vec<Oid>, Vec<Oid>) = wanted
            .iter()
            .partition(|id| held.has(**id) && repository.find_commit(**id).is_ok());
        if !missing.is_empty() {
            self.fetch(store, address, &missing, when, cancel)?;
        }
        // Used now, so they are among the newest.
        for id in there {
            repository
                .reference(&reference(when, id), id, true, "")
                .map_err(|error| unusable(store, &error))?;
        }
        self.clean(
            store,
            &repository,
            wanted.len(),
            !missing.is_empty(),
            cancel,
        );
        Ok(())
    }

    fn fetch(
        &self,
        store: &Path,
        address: &str,
        commits: &[Oid],
        when: u64,
        cancel: &AtomicBool,
    ) -> Result<(), Problem> {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let mut command = self.git(store);
        command.args([
            "fetch",
            "--quiet",
            "--depth=1",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--no-auto-maintenance",
            "--",
            address,
        ]);
        for id in commits {
            command.arg(format!("{id}:{}", reference(when, *id)));
        }
        match run_git(&mut command, cancel, self.timeout) {
            GitRun::Done => Ok(()),
            GitRun::Cancelled => Err(cancelled()),
            GitRun::Failed(reason) => Err(Problem::new(
                reason.replace(address, &without_credentials(address)),
            )),
        }
    }

    /// What cannot be deleted now is left for the next time.
    fn clean(
        &self,
        store: &Path,
        repository: &git2::Repository,
        asked: usize,
        has_fetched: bool,
        cancel: &AtomicBool,
    ) {
        let Ok(held) = Held::read(repository) else {
            return;
        };
        let mut seen = HashSet::new();
        let (newest, again): (Vec<_>, Vec<_>) =
            held.0.into_iter().partition(|(_, id)| seen.insert(*id));
        let kept = if newest.len() > self.most_held.max(asked) {
            self.kept.max(asked)
        } else {
            newest.len()
        };
        let gone = &newest[kept..];
        for (when, id) in again.iter().chain(gone) {
            if let Ok(mut old) = repository.find_reference(&reference(*when, *id)) {
                old.delete().ok();
            }
        }
        // Every fetch adds a pack, so there are many when an earlier clean-up was
        // stopped, and what it was for has no reference left to tell of it. One
        // that never comes to an end is waited for now and then, not every time.
        let packs = packs(store);
        let every = self.most_held.saturating_sub(self.kept).max(1);
        let is_behind = has_fetched && packs > self.most_held && packs.is_multiple_of(every);
        if !gone.is_empty() || is_behind {
            let mut command = self.git(store);
            command.args(["gc", "--quiet", "--prune=now"]);
            run_git_and_its_own(&mut command, cancel, CLEAN_TIMEOUT);
        }
    }

    /// Nothing of the environment names another repository, and nothing in the
    /// user's configuration runs beside the fetch.
    fn git(&self, store: &Path) -> Command {
        let mut command = Command::new(self.program);
        command.current_dir(store).arg("--git-dir=.");
        for setting in [
            "gc.auto=0",
            "maintenance.auto=false",
            "credential.interactive=never",
            "core.hooksPath=/dev/null",
            "core.logAllRefUpdates=false",
            "protocol.version=2",
            // A pack appears whole or not at all.
            "fetch.unpackLimit=1",
            "fetch.writeCommitGraph=false",
        ] {
            command.args(["-c", setting]);
        }
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_SHALLOW_FILE",
            "GIT_NAMESPACE",
        ] {
            command.env_remove(name);
        }
        // It goes before every `protocol.allow` in a configuration.
        command.env("GIT_ALLOW_PROTOCOL", self.protocols);
        if !has_own_ssh() {
            // Without it ssh asks in the terminal that Proofread was started in.
            command.env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes");
        }
        command
    }
}

fn has_own_ssh() -> bool {
    ["GIT_SSH_COMMAND", "GIT_SSH"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        || git2::Config::open_default()
            .is_ok_and(|config| config.get_entry("core.sshCommand").is_ok())
}

/// The commits held and when each was asked for last, in milliseconds, the
/// newest first.
struct Held(Vec<(u64, Oid)>);

impl Held {
    fn read(repository: &git2::Repository) -> Result<Self, Problem> {
        let mut held: Vec<(u64, Oid)> = repository
            .references_glob(&format!("{HELD}*"))
            .map_err(|error| unusable(repository.path(), &error))?
            .flatten()
            .filter_map(|reference| {
                let (when, id) = reference.name().ok()?.strip_prefix(HELD)?.split_once('/')?;
                let id = full_id(id).ok()?;
                (reference.target() == Some(id)).then_some((when.parse().ok()?, id))
            })
            .collect();
        held.sort_unstable_by(|one, other| other.cmp(one));
        Ok(Self(held))
    }

    fn has(&self, id: Oid) -> bool {
        self.0.iter().any(|(_, held)| *held == id)
    }

    /// Later than all of them, also when the clock was set back.
    fn next(&self) -> u64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|now| u64::try_from(now.as_millis()).ok())
            .unwrap_or_default();
        let last = self.0.first().map_or(0, |(when, _)| *when);
        now.max(last.saturating_add(1))
    }
}

fn reference(when: u64, id: Oid) -> String {
    format!("{HELD}{when}/{id}")
}

/// One process at a time: Git itself gives up when another one fetches.
fn make_and_lock(store: &Path, cancel: &AtomicBool, until: Instant) -> Result<File, Problem> {
    let failed = |error: &dyn std::fmt::Display| unusable(store, error);
    private_folders()
        .recursive(true)
        .create(store)
        .map_err(|error| failed(&error))?;
    if !fs::symlink_metadata(store).is_ok_and(|found| found.is_dir()) {
        return Err(failed(&"it is not a folder of its own"));
    }
    let lock = open_to_lock(&store.join("proofread.lock")).map_err(|error| failed(&error))?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::Error(error)) => return Err(failed(&error)),
            Err(TryLockError::WouldBlock) => {}
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        if Instant::now() >= until {
            return Err(failed(&"another fetch does not end"));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    // Left by a Git that was stopped, and nobody else's: the store is locked.
    for left in ["shallow.lock", "packed-refs.lock"] {
        fs::remove_file(store.join(left)).ok();
    }
    for (file, name) in in_packs(store) {
        // With a `.keep` a pack is never removed. Git makes one while it fetches.
        if name.starts_with("tmp_") || name.ends_with(".keep") {
            fs::remove_file(file).ok();
        }
    }
    Ok(lock)
}

fn packs(store: &Path) -> usize {
    let is_pack = |name: &str| name.starts_with("pack-") && name.ends_with(".pack");
    in_packs(store).filter(|(_, name)| is_pack(name)).count()
}

fn in_packs(store: &Path) -> impl Iterator<Item = (PathBuf, String)> {
    let entries = fs::read_dir(store.join("objects/pack"));
    entries
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.path(), entry.file_name().into_string().ok()?)))
}

/// For who holds the lock.
fn open_store(store: &Path) -> Result<git2::Repository, Problem> {
    if !store.join("HEAD").is_file() {
        let mut options = git2::RepositoryInitOptions::new();
        options.bare(true).external_template(false);
        git2::Repository::init_opts(store, &options).map_err(|error| unusable(store, &error))?;
    }
    git2::Repository::open_bare(store).map_err(|error| unusable(store, &error))
}

fn unusable(store: &Path, error: &dyn std::fmt::Display) -> Problem {
    Problem::new(format!(
        "The place for fetched commits, {}, could not be used: {error}",
        store.display()
    ))
}

fn cancelled() -> Problem {
    Problem::new("Fetch cancelled.")
}

/// `https://`, `ssh://` or `user@host:path`. Everything else that Git takes can
/// read this machine or, as `ext::`, run a command.
fn is_allowed(address: &str) -> bool {
    if address.len() > MAX_ADDRESS_BYTES
        || address
            .chars()
            .any(|letter| letter.is_control() || letter.is_whitespace())
    {
        return false;
    }
    let is_plain = |name: &str| {
        !name.is_empty()
            && !name.starts_with('-')
            && name
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || "._-".contains(letter))
    };
    let web = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("ssh://"));
    if let Some(rest) = web {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, host) = authority.rsplit_once('@').unwrap_or(("", authority));
        return !user.starts_with('-')
            && !host.is_empty()
            && !host.starts_with(['-', ':'])
            && !path.is_empty();
    }
    let Some((who, path)) = address.split_once(':') else {
        return false;
    };
    let Some((user, host)) = who.split_once('@') else {
        return false;
    };
    is_plain(user) && is_plain(host) && !path.is_empty() && !path.starts_with(['-', ':'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote() -> (tempfile::TempDir, git2::Repository) {
        let folder = tempfile::tempdir().unwrap();
        let repository = git2::Repository::init_bare(folder.path()).unwrap();
        (folder, repository)
    }

    /// Each has the one before for a parent, and only the last has a branch.
    fn commits(remote: &git2::Repository, count: usize) -> Vec<String> {
        let who = git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(0, 0)).unwrap();
        let mut made: Vec<Oid> = Vec::new();
        for number in 0..count {
            let blob = remote.blob(format!("{number}\n").as_bytes()).unwrap();
            let mut builder = remote.treebuilder(None).unwrap();
            builder.insert("a.txt", blob, 0o100_644).unwrap();
            let tree = remote.find_tree(builder.write().unwrap()).unwrap();
            let parent = made.last().map(|id| remote.find_commit(*id).unwrap());
            let parents: Vec<_> = parent.iter().collect();
            let id = remote
                .commit(
                    Some("refs/heads/main"),
                    &who,
                    &who,
                    "A commit",
                    &tree,
                    &parents,
                )
                .unwrap();
            made.push(id);
        }
        made.iter().map(Oid::to_string).collect()
    }

    fn from_files(program: &OsStr) -> Fetch<'_> {
        Fetch {
            program,
            protocols: "file",
            timeout: Duration::from_secs(60),
            kept: KEPT,
            most_held: MOST_HELD,
        }
    }

    fn address(remote: &tempfile::TempDir) -> String {
        format!("file://{}", remote.path().display())
    }

    fn held(store: &Path) -> Vec<String> {
        let repository = git2::Repository::open_bare(store).unwrap();
        let held = Held::read(&repository).unwrap();
        held.0.iter().map(|(_, id)| id.to_string()).collect()
    }

    fn has(store: &Path, id: &str) -> bool {
        let repository = git2::Repository::open_bare(store).unwrap();
        repository.find_commit(Oid::from_str(id).unwrap()).is_ok()
    }

    /// A stand-in for Git, which Windows cannot run.
    #[cfg(unix)]
    fn script(folder: &Path, text: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = folder.join("git.sh");
        fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn exactly_the_commits_asked_for_are_fetched_into_a_private_store() {
        let (from, remote) = remote();
        let all = commits(&remote, 4);
        let place = tempfile::tempdir().unwrap();
        let store = place.path().join("fetched/store");
        let asked = [all[1].as_str(), all[2].as_str(), all[1].as_str()];
        let cancel = AtomicBool::new(false);
        from_files(OsStr::new("git"))
            .run(&store, &address(&from), &asked, &cancel)
            .expect("a fetch");

        assert_eq!(held(&store).len(), 2);
        let there: Vec<bool> = all.iter().map(|id| has(&store, id)).collect();
        assert_eq!(there, [false, true, true, false]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&store).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        assert!(!store.join("FETCH_HEAD").exists());
        let hooks: Vec<_> = fs::read_dir(store.join("hooks"))
            .into_iter()
            .flatten()
            .map(|hook| hook.unwrap().file_name())
            .filter(|name| name != "README.sample")
            .collect();
        assert!(hooks.is_empty(), "{hooks:?}");

        let tree = crate::tree_of(&store, &all[2]).unwrap().expect("a tree");
        assert_eq!(
            crate::read_tree_file(&store, &tree, "a.txt", 100).unwrap(),
            b"2\n"
        );
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(
            crate::write_tree(&store, &tree, folder.path())
                .unwrap()
                .files,
            1
        );
    }

    #[test]
    fn what_is_held_is_not_fetched_again() {
        let (from, remote) = remote();
        let all = commits(&remote, 2);
        let store = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let git = from_files(OsStr::new("git"));
        git.run(store.path(), &address(&from), &[&all[0]], &cancel)
            .unwrap();
        git.run(store.path(), &address(&from), &[&all[1]], &cancel)
            .unwrap();
        assert_eq!(held(store.path()), [all[1].clone(), all[0].clone()]);

        let never = from_files(OsStr::new("/nonexistent/git"));
        never
            .run(store.path(), &address(&from), &[&all[0]], &cancel)
            .expect("nothing to fetch");
        assert_eq!(
            held(store.path()),
            [all[0].clone(), all[1].clone()],
            "it is the newest now"
        );
    }

    #[test]
    fn a_commit_without_its_reference_is_fetched_again() {
        let (from, remote) = remote();
        let all = commits(&remote, 1);
        let store = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let git = from_files(OsStr::new("git"));
        git.run(store.path(), &address(&from), &[&all[0]], &cancel)
            .unwrap();
        let repository = git2::Repository::open_bare(store.path()).unwrap();
        for reference in repository.references_glob("refs/proofread/*").unwrap() {
            reference.unwrap().delete().unwrap();
        }
        assert!(has(store.path(), &all[0]));
        let never = from_files(OsStr::new("/nonexistent/git"));
        assert!(
            never
                .run(store.path(), &address(&from), &[&all[0]], &cancel)
                .is_err()
        );
        // What a Git that was killed leaves does not stop the next one.
        fs::write(store.path().join("shallow.lock"), "").unwrap();
        git.run(store.path(), &address(&from), &[&all[0]], &cancel)
            .unwrap();
        assert_eq!(held(store.path()), [all[0].clone()]);
    }

    #[test]
    fn only_the_newest_are_kept_and_the_others_leave_the_disk() {
        let (from, remote) = remote();
        let all = commits(&remote, 5);
        let store = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let git = Fetch {
            kept: 2,
            most_held: 3,
            ..from_files(OsStr::new("git"))
        };
        for id in &all[..3] {
            git.run(store.path(), &address(&from), &[id], &cancel)
                .unwrap();
        }
        assert_eq!(held(store.path()).len(), 3);
        git.run(store.path(), &address(&from), &[&all[3]], &cancel)
            .unwrap();
        assert_eq!(held(store.path()), [all[3].clone(), all[2].clone()]);
        let there: Vec<bool> = all.iter().map(|id| has(store.path(), id)).collect();
        assert_eq!(there, [false, false, true, true, false]);

        let every: Vec<&str> = all.iter().map(String::as_str).collect();
        git.run(store.path(), &address(&from), &every, &cancel)
            .unwrap();
        assert_eq!(held(store.path()).len(), 5, "all that is asked for at once");
    }

    #[cfg(unix)]
    #[test]
    fn a_clean_up_that_was_stopped_is_done_the_next_time() {
        let (from, remote) = remote();
        let all = commits(&remote, 5);
        let place = tempfile::tempdir().unwrap();
        let store = place.path().join("store");
        let cancel = AtomicBool::new(false);
        let git = script(
            place.path(),
            r#"case " $* " in *" gc "*) exit 1;; esac; exec git "$@""#,
        );
        let few = |program| Fetch {
            kept: 2,
            most_held: 3,
            ..from_files(program)
        };
        for id in &all[..4] {
            few(git.as_os_str())
                .run(&store, &address(&from), &[id], &cancel)
                .unwrap();
        }
        assert_eq!(held(&store).len(), 2);
        assert!(has(&store, &all[0]));

        // What is held already is not made to wait for it.
        few(OsStr::new("git"))
            .run(&store, &address(&from), &[&all[3]], &cancel)
            .unwrap();
        assert!(has(&store, &all[0]));
        few(OsStr::new("git"))
            .run(&store, &address(&from), &[&all[4]], &cancel)
            .unwrap();
        assert!(!has(&store, &all[0]));
        assert_eq!(packs(&store), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_clean_up_that_is_stopped_ends_with_all_it_started() {
        let place = tempfile::tempdir().unwrap();
        let mark = place.path().join("mark");
        let git = script(
            place.path(),
            &format!("(sleep 1; echo late > '{}') & wait", mark.display()),
        );
        let run = run_git_and_its_own(
            &mut Command::new(git),
            &AtomicBool::new(false),
            Duration::from_millis(200),
        );
        assert!(matches!(run, GitRun::Failed(_)));
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!mark.exists());
    }

    #[test]
    fn what_a_fetch_that_was_stopped_had_received_is_removed() {
        let (from, remote) = remote();
        let all = commits(&remote, 1);
        let store = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let git = from_files(OsStr::new("git"));
        let run = || git.run(store.path(), &address(&from), &[&all[0]], &cancel);
        run().unwrap();
        let parts = ["tmp_pack_a1b2c3", "pack-a1b2c3.keep"]
            .map(|name| store.path().join("objects/pack").join(name));
        for part in &parts {
            fs::write(part, "PACK").unwrap();
        }
        run().unwrap();
        assert!(!parts.iter().any(|part| part.exists()));
        assert!(has(store.path(), &all[0]) && packs(store.path()) == 1);
    }

    #[test]
    fn a_commit_the_server_does_not_have_is_a_problem() {
        let (from, remote) = remote();
        commits(&remote, 1);
        let store = tempfile::tempdir().unwrap();
        let problem = from_files(OsStr::new("git"))
            .run(
                store.path(),
                &address(&from),
                &[&"12".repeat(20)],
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert!(problem.message().starts_with("Fetch failed: "), "{problem}");
        assert!(held(store.path()).is_empty());
    }

    #[test]
    fn git_itself_refuses_another_transport() {
        let (from, remote) = remote();
        let all = commits(&remote, 1);
        let store = tempfile::tempdir().unwrap();
        let git = Fetch {
            protocols: "https:ssh",
            ..from_files(OsStr::new("git"))
        };
        let problem = git
            .run(
                store.path(),
                &address(&from),
                &[&all[0]],
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert!(problem.message().contains("not allowed"), "{problem}");
    }

    #[cfg(unix)]
    #[test]
    fn a_password_in_the_address_is_not_repeated() {
        let place = tempfile::tempdir().unwrap();
        let git = script(place.path(), "echo \"cannot reach $*\" >&2; exit 1");
        let problem = from_files(git.as_os_str())
            .run(
                &place.path().join("store"),
                "https://me:secret@example.com/o/r",
                &[&"12".repeat(20)],
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert!(
            problem.message().contains("https://example.com/o/r"),
            "{problem}"
        );
        assert!(!problem.message().contains("secret"), "{problem}");
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_fetch_is_cancelled_and_ends_by_itself() {
        let place = tempfile::tempdir().unwrap();
        let git = script(place.path(), "exec sleep 30");
        let run = |timeout, cancel: &AtomicBool| {
            Fetch {
                timeout,
                ..from_files(git.as_os_str())
            }
            .run(
                &place.path().join("store"),
                "https://example.com/o/r",
                &[&"12".repeat(20)],
                cancel,
            )
            .unwrap_err()
        };
        let started = Instant::now();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&cancel);
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::Relaxed);
        });
        let stopped = run(Duration::from_secs(20), &cancel);
        stopper.join().unwrap();
        assert_eq!(stopped.message(), "Fetch cancelled.");
        let late = run(Duration::from_millis(200), &AtomicBool::new(false));
        assert!(late.message().contains("timed out"), "{late}");
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn only_https_and_ssh_addresses_are_taken() {
        for good in [
            "https://github.com/o/r.git",
            "https://user@example.com:8443/o/r",
            "ssh://git@example.com:2222/o/r.git",
            "ssh://git@[::1]/o/r.git",
            "git@github.com:o/r.git",
        ] {
            assert!(is_allowed(good), "{good}");
        }
        let store = tempfile::tempdir().unwrap();
        let store = store.path().join("store");
        for bad in [
            "",
            "-oProxyCommand=x",
            "--upload-pack=x",
            "/srv/git/r",
            "../r",
            "file:///srv/git/r",
            "http://example.com/o/r",
            "git://example.com/o/r",
            "ext::sh -c x",
            "ext::sh",
            "ext::a@b:c",
            "a@ext::sh",
            "https://",
            "https:///o/r",
            "https://example.com",
            "ssh://-oProxyCommand=x/o/r",
            "ssh://git@-oProxyCommand=x/o/r",
            "ssh://-x@example.com/o/r",
            "git@-oProxyCommand=x:o/r",
            "-git@example.com:o/r",
            "git@example.com:-o",
            "git@example.com:",
            "https://example.com/o/r\n",
            "https://example.com/o /r",
        ] {
            let refused = fetch_revisions(&store, bad, &["12"], &AtomicBool::new(false));
            assert!(
                refused
                    .unwrap_err()
                    .message()
                    .contains("not an https or ssh"),
                "{bad}"
            );
        }
        assert!(!store.exists());
        for id in ["", "HEAD", "--all", "1234", "+refs/heads/main:refs/heads/x"] {
            assert!(
                fetch_revisions(
                    &store,
                    "https://example.com/o/r",
                    &[id],
                    &AtomicBool::new(false)
                )
                .is_err(),
                "{id}"
            );
        }
        assert!(!store.exists());
    }
}
