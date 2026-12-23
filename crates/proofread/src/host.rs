use std::collections::VecDeque;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use proofread_comparison::{BranchComparison, Content, FileId, PinnedRevision};
use proofread_git::{
    BranchRequest, BranchTips, CommitDescription, CommitHolding, CommitReview, ComparisonBase,
    FetchOutcome, FileHistoryPage, FileHistoryPath, HistoryPage, HistoryScope, HistorySearch,
    HistorySearchPage, NavigationCatalog, Nearby, NewSince, Problem, RefTip, RemoteAddress,
    RepositoryId, RepositoryOpen,
};
use proofread_language::{Ask, Languages, MAX_SOURCE_BYTES, Progress, Source};
use proofread_remote_client::{
    Alias, RemoteHosts, RemoteLocation, ReviewSide, Setup, SideBlob, SideReview,
};

pub(crate) const CHECKOUT_NOT_REMOTE: &str =
    "Check out isn't available for remote repositories yet.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepositoryLocation {
    Local(PathBuf),
    Remote(RemoteLocation),
}

impl RepositoryLocation {
    pub fn path(&self) -> &Path {
        match self {
            Self::Local(path) => path,
            Self::Remote(remote) => remote.path(),
        }
    }

    pub fn host(&self) -> Option<&str> {
        match self {
            Self::Local(_) => None,
            Self::Remote(remote) => Some(remote.alias().as_str()),
        }
    }

    pub(crate) fn saved(repository: &str, host: Option<&str>, path: &Path) -> Option<Self> {
        let named = proofread_git::RepositoryId::host_named(repository);
        match host {
            None if named.is_none() => Some(Self::Local(path.to_path_buf())),
            Some(host) if named == Some(host) => {
                let alias = Alias::new(host).ok()?;
                Some(Self::Remote(RemoteLocation::new(alias, path).ok()?))
            }
            _ => None,
        }
    }

    pub fn display(&self) -> String {
        match self {
            Self::Local(path) => path.display().to_string(),
            Self::Remote(remote) => remote.to_string(),
        }
    }
}

#[derive(Clone)]
pub(crate) enum RepositoryHost {
    Local,
    Remote {
        hosts: Arc<RemoteHosts>,
        alias: Alias,
    },
}

impl RepositoryHost {
    pub(crate) fn of(location: &RepositoryLocation, hosts: &Arc<RemoteHosts>) -> Self {
        match location {
            RepositoryLocation::Local(_) => Self::Local,
            RepositoryLocation::Remote(remote) => Self::Remote {
                hosts: Arc::clone(hosts),
                alias: remote.alias().clone(),
            },
        }
    }

    pub(crate) fn alias(&self) -> Option<&Alias> {
        match self {
            Self::Local => None,
            Self::Remote { alias, .. } => Some(alias),
        }
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }

    pub(crate) fn open(&self, path: &Path) -> RepositoryOpen {
        self.open_reporting(path, &Setup::quiet())
    }

    fn open_reporting(&self, path: &Path, setup: &Setup<'_>) -> RepositoryOpen {
        match self {
            Self::Local => proofread_git::open(path),
            Self::Remote { hosts, alias } => hosts
                .open_reporting(alias, path, setup)
                .on_host(alias.as_str()),
        }
    }

    /// Not on the background executor: the first connect to a host, or the
    /// first after an update, installs the helper and holds its thread for as
    /// long as the upload takes, while the executor's threads serve every
    /// other read.
    pub(crate) async fn open_on_thread(
        &self,
        path: PathBuf,
        mut setting_up: impl FnMut() -> bool,
    ) -> Option<RepositoryOpen> {
        let (sender, progress) = mailbox();
        let host = self.clone();
        let read = path.clone();
        let started = std::thread::Builder::new()
            .name("proofread-open-remote".to_owned())
            .spawn(move || {
                let setting_up = || sender.send(OpenProgress::SettingUp);
                let opened = host.open_reporting(&read, &Setup::new(&setting_up));
                sender.send(OpenProgress::Opened(opened));
            });
        // A thread that could not start dropped its sender: the mailbox is
        // closed, and the open comes to no answer.
        drop(started);
        while let Some(message) = progress.next().await {
            match message {
                OpenProgress::SettingUp => {
                    if !setting_up() {
                        return None;
                    }
                }
                OpenProgress::Opened(opened) => return Some(opened),
            }
        }
        Some(self.open_without_answer(&path))
    }

    fn open_without_answer(&self, path: &Path) -> proofread_git::RepositoryOpen {
        let host = self
            .alias()
            .map_or_else(|| "the host".to_owned(), ToString::to_string);
        proofread_git::RepositoryOpen::Unusable {
            path: path.to_path_buf(),
            problem: format!("Opening the repository on {host} ended without an answer."),
        }
    }

    pub(crate) fn nearby(&self, path: &Path) -> Option<Nearby> {
        match self {
            Self::Local => proofread_git::nearby(path),
            Self::Remote { .. } => None,
        }
    }

    pub(crate) fn read_history_scoped(
        &self,
        path: &Path,
        scope: HistoryScope<'_>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, Problem> {
        match self {
            Self::Local => proofread_git::read_history_at(path, scope, after, limit),
            Self::Remote { hosts, alias } => {
                hosts.read_history_scoped(alias, path, scope, after, limit)
            }
        }
    }

    pub(crate) fn search_history(
        &self,
        path: &Path,
        scope: HistoryScope<'_>,
        search: &HistorySearch,
        after: Option<&str>,
    ) -> Result<HistorySearchPage, Problem> {
        let limit = proofread_git::HISTORY_SEARCH_LIMIT;
        match self {
            Self::Local => proofread_git::search_history(path, scope, search, after, limit),
            Self::Remote { hosts, alias } => {
                hosts.search_history(alias, path, scope, search, after, limit)
            }
        }
    }

    pub(crate) fn read_new_since(
        &self,
        path: &Path,
        was: &str,
        tip: &str,
    ) -> Result<NewSince, Problem> {
        match self {
            Self::Local => proofread_git::read_new_since(path, was, tip),
            Self::Remote { hosts, alias } => hosts.read_new_since(alias, path, was, tip),
        }
    }

    pub(crate) fn count_files(
        &self,
        path: &Path,
        commits: &[String],
    ) -> Result<Vec<Option<usize>>, Problem> {
        match self {
            Self::Local => proofread_git::count_files(path, commits),
            Self::Remote { hosts, alias } => hosts.count_files(alias, path, commits),
        }
    }

    pub(crate) fn read_commit_holding(
        &self,
        path: &Path,
        commit: &str,
        branches: &[RefTip],
        default: Option<&RefTip>,
    ) -> Result<CommitHolding, Problem> {
        match self {
            Self::Local => proofread_git::read_commit_holding(path, commit, branches, default),
            Self::Remote { hosts, alias } => {
                hosts.read_commit_holding(alias, path, commit, branches, default)
            }
        }
    }

    pub(crate) fn commits_between(
        &self,
        path: &Path,
        base: &str,
        tip: &str,
    ) -> Result<usize, Problem> {
        match self {
            Self::Local => proofread_git::commits_between(path, base, tip),
            Self::Remote { hosts, alias } => hosts.commits_between(alias, path, base, tip),
        }
    }

    pub(crate) fn read_navigation(&self, path: &Path) -> Result<NavigationCatalog, Problem> {
        match self {
            Self::Local => proofread_git::read_navigation(path),
            Self::Remote { hosts, alias } => hosts.read_navigation(alias, path),
        }
    }

    pub(crate) fn describe_commit(
        &self,
        path: &Path,
        oid: &str,
    ) -> Result<CommitDescription, Problem> {
        match self {
            Self::Local => proofread_git::describe_commit(path, oid),
            Self::Remote { hosts, alias } => hosts.describe_commit(alias, path, oid),
        }
    }

    pub(crate) fn read_commit_based(
        &self,
        path: &Path,
        oid: &str,
        base: &ComparisonBase,
    ) -> Result<CommitReview, Problem> {
        match self {
            Self::Local => proofread_git::read_commit_based(path, oid, base),
            Self::Remote { hosts, alias } => hosts.read_commit_based(alias, path, oid, base),
        }
    }

    pub(crate) fn read_branch_comparison(
        &self,
        path: &Path,
        request: &BranchRequest,
    ) -> Result<BranchComparison, Problem> {
        match self {
            Self::Local => proofread_git::read_branch_comparison(path, request),
            Self::Remote { hosts, alias } => hosts.read_branch_comparison(alias, path, request),
        }
    }

    pub(crate) fn check_branch_tips(
        &self,
        path: &Path,
        base: &PinnedRevision,
        head: &PinnedRevision,
    ) -> Result<BranchTips, Problem> {
        match self {
            // Looking at uncommitted files may keep a copy of them, which is
            // done on this machine only.
            Self::Local if proofread_git::is_uncommitted_name(head.name()) => {
                proofread_git::check_uncommitted(path, base, head)
            }
            Self::Local => proofread_git::check_branch_tips(path, base, head),
            Self::Remote { hosts, alias } => hosts.check_branch_tips(alias, path, base, head),
        }
    }

    pub(crate) fn read_file_history(
        &self,
        path: &Path,
        file: &FileHistoryPath,
        limit: usize,
    ) -> Result<FileHistoryPage, Problem> {
        match self {
            Self::Local => proofread_git::read_file_history(path, file, limit),
            Self::Remote { hosts, alias } => {
                hosts.read_file_history(alias, path, file, None, limit)
            }
        }
    }

    pub(crate) fn read_remotes(&self, path: &Path) -> Result<Vec<RemoteAddress>, String> {
        match self {
            Self::Local => Ok(proofread_git::read_remotes(path)),
            Self::Remote { hosts, alias } => hosts
                .read_remotes(alias, path)
                .map_err(|problem| problem.message().to_owned()),
        }
    }

    pub(crate) fn fetch(
        &self,
        path: &Path,
        expected: Option<&RepositoryId>,
        remote: Option<&str>,
        cancel: &AtomicBool,
    ) -> FetchOutcome {
        match self {
            Self::Local => proofread_git::fetch_repository_checked(path, expected, remote, cancel),
            Self::Remote { hosts, alias } => hosts.fetch(alias, path, remote, cancel),
        }
    }

    pub(crate) async fn fetch_on_thread(
        &self,
        path: PathBuf,
        expected: Option<RepositoryId>,
        remote: Option<String>,
        cancel: Arc<AtomicBool>,
    ) -> FetchOutcome {
        let (sender, answer) = mailbox();
        let host = self.clone();
        let started = std::thread::Builder::new()
            .name("proofread-fetch".to_owned())
            .spawn(move || {
                let outcome = host.fetch(&path, expected.as_ref(), remote.as_deref(), &cancel);
                sender.send(outcome);
            });
        drop(started);
        answer.next().await.unwrap_or(FetchOutcome::Failed {
            reason: "Fetching ended without an answer.".to_owned(),
            summary: None,
        })
    }

    pub(crate) fn read_side(
        &self,
        path: &Path,
        review: &SideReview,
        file: &FileId,
        side: ReviewSide,
        blob: Option<SideBlob>,
    ) -> Result<Content, Problem> {
        match self {
            Self::Local => Err(Problem::new("This review has no content left to read.")),
            Self::Remote { hosts, alias } => hosts.read_side(alias, path, review, file, side, blob),
        }
    }

    /// Asks, or says how far an earlier ask has come: it is called again until
    /// it is done.
    pub(crate) fn ask_language(
        &self,
        languages: &Languages,
        path: &Path,
        ask: &Ask,
    ) -> Result<Progress, Problem> {
        match self {
            Self::Local => {
                let (path, tree) = (path.to_path_buf(), ask.tree.id.clone());
                Ok(languages.ask(ask, move |folder| {
                    proofread_git::write_tree(&path, &tree, folder)
                        .map(drop)
                        .map_err(|problem| problem.message().to_owned())
                }))
            }
            Self::Remote { alias, .. } => Err(not_there_yet(alias)),
        }
    }

    /// The text of one file of a tree object.
    pub(crate) fn read_tree_file(
        &self,
        path: &Path,
        tree: &str,
        file: &str,
    ) -> Result<String, Problem> {
        match self {
            Self::Local => {
                let bytes = proofread_git::read_tree_file(path, tree, file, MAX_SOURCE_BYTES)?;
                String::from_utf8(bytes).map_err(|_| {
                    Problem::new(format!("{file} can't be shown: it is not text in UTF-8."))
                })
            }
            Self::Remote { alias, .. } => Err(not_there_yet(alias)),
        }
    }

    /// The text of a file that an answer named outside the tree.
    pub(crate) fn read_outside(
        &self,
        languages: &Languages,
        source: &Source,
    ) -> Result<String, Problem> {
        match self {
            Self::Local => languages.read_outside(source).map_err(Problem::new),
            Self::Remote { alias, .. } => Err(not_there_yet(alias)),
        }
    }

    pub(crate) fn stop_languages(&self, languages: &Languages, repository: &str) {
        match self {
            Self::Local => languages.stop(repository),
            Self::Remote { .. } => {}
        }
    }
}

fn not_there_yet(alias: &Alias) -> Problem {
    Problem::new(format!("Names can't be looked up on {alias} yet."))
}

pub(crate) enum OpenProgress {
    SettingUp,
    Opened(RepositoryOpen),
}

pub(crate) struct Mailbox<T> {
    shared: Arc<Mutex<Shared<T>>>,
}

pub(crate) struct Sender<T> {
    shared: Arc<Mutex<Shared<T>>>,
}

struct Shared<T> {
    queue: VecDeque<T>,
    closed: bool,
    waker: Option<Waker>,
}

pub(crate) fn mailbox<T>() -> (Sender<T>, Mailbox<T>) {
    let shared = Arc::new(Mutex::new(Shared {
        queue: VecDeque::new(),
        closed: false,
        waker: None,
    }));
    (
        Sender {
            shared: Arc::clone(&shared),
        },
        Mailbox { shared },
    )
}

fn lock<T>(shared: &Mutex<Shared<T>>) -> std::sync::MutexGuard<'_, Shared<T>> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl<T> Sender<T> {
    pub(crate) fn send(&self, message: T) {
        let waker = {
            let mut shared = lock(&self.shared);
            shared.queue.push_back(message);
            shared.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let waker = {
            let mut shared = lock(&self.shared);
            shared.closed = true;
            shared.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Mailbox<T> {
    pub(crate) async fn next(&self) -> Option<T> {
        poll_fn(|context| {
            let mut shared = lock(&self.shared);
            if let Some(message) = shared.queue.pop_front() {
                return Poll::Ready(Some(message));
            }
            if shared.closed {
                return Poll::Ready(None);
            }
            shared.waker = Some(context.waker().clone());
            Poll::Pending
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_path_is_only_opened_on_the_host_its_identity_names() {
        let path = Path::new("/srv/app");
        assert_eq!(
            RepositoryLocation::saved("/srv/app/.git", None, path),
            Some(RepositoryLocation::Local(path.to_path_buf()))
        );
        let remote = RepositoryLocation::saved("ssh://dev/srv/app/.git", Some("dev"), path)
            .expect("a remote location");
        assert_eq!(remote.host(), Some("dev"));
        assert_eq!(remote.display(), "ssh://dev/srv/app");
        for (repository, host) in [
            ("ssh://dev/srv/app/.git", None),
            ("/srv/app/.git", Some("dev")),
            ("ssh://dev/srv/app/.git", Some("other")),
            (
                "ssh://-oProxyCommand=x/srv/app/.git",
                Some("-oProxyCommand=x"),
            ),
        ] {
            assert_eq!(
                RepositoryLocation::saved(repository, host, path),
                None,
                "{repository} on {host:?}"
            );
        }
    }
}
