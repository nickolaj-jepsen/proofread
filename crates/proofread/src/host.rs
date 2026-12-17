//! The host layer: where a repository's reads run.
//!
//! A repository is on this machine or on another host reached over ssh. Each
//! read here mirrors one `proofread_git` function: on this machine it calls
//! that function, and on another host it asks the helper there
//! ([`proofread_remote_client`]). Either way the call blocks, so it is made on
//! the background executor, as local reads always have been.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use proofread_comparison::{BranchComparison, Content, FileId, PinnedRevision};
use proofread_git::{
    BranchRequest, BranchTips, CommitDescription, CommitHolding, CommitReview, ComparisonBase,
    FileHistoryPage, FileHistoryPath, HistoryPage, HistoryScope, NavigationCatalog, Nearby,
    NewSince, Problem, RefTip, RemoteAddress, RepositoryOpen,
};
use proofread_remote_client::{
    Alias, RemoteHosts, RemoteLocation, ReviewSide, Setup, SideBlob, SideReview,
};

/// Why Check out is not offered for a repository on another host: those are
/// read-only for now.
pub(crate) const CHECKOUT_NOT_REMOTE: &str =
    "Check out isn't available for remote repositories yet.";

/// Where a repository is: a folder on this machine, or on another host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepositoryLocation {
    /// A folder on this machine.
    Local(PathBuf),
    /// A folder on a host reached over ssh.
    Remote(RemoteLocation),
}

impl RepositoryLocation {
    /// The repository's path on its own host.
    pub fn path(&self) -> &Path {
        match self {
            Self::Local(path) => path,
            Self::Remote(remote) => remote.path(),
        }
    }

    /// The alias of the host the repository is on, when it is not this machine.
    pub fn host(&self) -> Option<&str> {
        match self {
            Self::Local(_) => None,
            Self::Remote(remote) => Some(remote.alias().as_str()),
        }
    }

    /// Where a saved checkout is: `path` on `host`, or on this machine without
    /// one. `repository` is the identity saved beside it, which must name the
    /// same host: a path is only ever opened on the machine its identity says,
    /// so a document that disagrees with itself, or a remote identity with no
    /// host, opens nothing.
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

    /// How the location is written: the path, or `ssh://<alias><path>`.
    pub fn display(&self) -> String {
        match self {
            Self::Local(path) => path.display().to_string(),
            Self::Remote(remote) => remote.to_string(),
        }
    }
}

/// Where the open repository's reads run.
#[derive(Clone)]
pub(crate) enum RepositoryHost {
    /// On this machine, through `proofread_git`.
    Local,
    /// Through the helper on `alias`.
    Remote {
        hosts: Arc<RemoteHosts>,
        alias: Alias,
    },
}

impl RepositoryHost {
    /// The host `location` is on, reached through `hosts`.
    pub(crate) fn of(location: &RepositoryLocation, hosts: &Arc<RemoteHosts>) -> Self {
        match location {
            RepositoryLocation::Local(_) => Self::Local,
            RepositoryLocation::Remote(remote) => Self::Remote {
                hosts: Arc::clone(hosts),
                alias: remote.alias().clone(),
            },
        }
    }

    /// The host's alias, when the reads run on another host.
    pub(crate) fn alias(&self) -> Option<&Alias> {
        match self {
            Self::Local => None,
            Self::Remote { alias, .. } => Some(alias),
        }
    }

    /// Whether the reads run on another host.
    pub(crate) fn is_remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }

    /// `proofread_git::open` of `path` on this host, named as this machine
    /// knows it (a remote repository's identity carries its host).
    pub(crate) fn open(&self, path: &Path) -> RepositoryOpen {
        self.open_reporting(path, &Setup::quiet())
    }

    /// [`Self::open`], telling `setup` when the host is set up first, as when
    /// its helper is installed.
    fn open_reporting(&self, path: &Path, setup: &Setup<'_>) -> RepositoryOpen {
        match self {
            Self::Local => proofread_git::open(path),
            Self::Remote { hosts, alias } => hosts
                .open_reporting(alias, path, setup)
                .on_host(alias.as_str()),
        }
    }

    /// Open `path` on a thread of its own, and wait for how it went.
    ///
    /// Not on the background executor: the first connect to a host, or the
    /// first after an update, installs the helper and holds its thread for as
    /// long as the upload takes, while the executor's threads serve every
    /// other read. `setting_up` is called when the host is being set up
    /// first; when it returns false the wait is abandoned and the answer is
    /// none. A thread that ends without answering, as a panic does, comes to
    /// [`Self::open_without_answer`].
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

    /// What an open on a thread of its own comes to when the thread ends
    /// without answering, as a panic does.
    fn open_without_answer(&self, path: &Path) -> proofread_git::RepositoryOpen {
        let host = self
            .alias()
            .map_or_else(|| "the host".to_owned(), ToString::to_string);
        proofread_git::RepositoryOpen::Unusable {
            path: path.to_path_buf(),
            problem: format!("Opening the repository on {host} ended without an answer."),
        }
    }

    /// The repositories near a folder that is not one. Only asked on this
    /// machine: a remote folder that cannot be opened shows its problem alone.
    pub(crate) fn nearby(&self, path: &Path) -> Option<Nearby> {
        match self {
            Self::Local => proofread_git::nearby(path),
            Self::Remote { .. } => None,
        }
    }

    /// One page of the history `scope` names: a ref's own commits, or the
    /// graph of the tips that are not hidden. The hidden refs are sent with
    /// every page, the first and each load-more alike, so a remote host walks
    /// the same graph this one would.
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

    /// `proofread_git::read_new_since`: how `tip` compares with the head of an
    /// earlier review (`was`).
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

    /// `proofread_git::read_commit_holding`: which of `branches` hold
    /// `commit`, and how each stands against `default`.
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

    /// `proofread_git::commits_between`: how many commits `tip` reaches that
    /// `base` does not.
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

    /// The repository's remotes, or why its host could not be asked. This
    /// waits on the other host for a remote repository, so it is made on the
    /// background executor.
    pub(crate) fn read_remotes(&self, path: &Path) -> Result<Vec<RemoteAddress>, String> {
        match self {
            Self::Local => Ok(proofread_git::read_remotes(path)),
            Self::Remote { hosts, alias } => hosts
                .read_remotes(alias, path)
                .map_err(|problem| problem.message().to_owned()),
        }
    }

    /// One side of one file of a review, which a remote review left unloaded
    /// when it was past the helper's budget. A review read on this machine
    /// never leaves one, so there is nothing to read.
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
}

/// What an open made on its own thread says while it runs.
pub(crate) enum OpenProgress {
    /// The host is being set up: its helper is installed first.
    SettingUp,
    /// The open's outcome, the last message.
    Opened(RepositoryOpen),
}

/// The receiving end of messages sent from another thread, read on the UI
/// thread with [`Mailbox::next`].
pub(crate) struct Mailbox<T> {
    shared: Arc<Mutex<Shared<T>>>,
}

/// The sending end of a [`Mailbox`]; dropping it closes the mailbox.
struct Sender<T> {
    shared: Arc<Mutex<Shared<T>>>,
}

struct Shared<T> {
    queue: VecDeque<T>,
    closed: bool,
    waker: Option<Waker>,
}

fn mailbox<T>() -> (Sender<T>, Mailbox<T>) {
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
    fn send(&self, message: T) {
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
    /// The next message, or none once the sender is gone and every message
    /// has been read.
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

    /// A saved path is opened on the machine its identity names, or nowhere.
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
