//! "Waiting for your review": the sidebar's first section, which lists the open
//! pull requests whose review is requested from the connected account, for the
//! open repository's forge remote.
//!
//! The list is the forge provider's `list` operation, asked for the repository
//! the remote names (its web address, with any credential removed). The
//! extension host makes the provider's reads with the account's token; this
//! module only decides what to ask, when, and what to say. A read starts when
//! the repository opens, when the window is activated and on request, and runs
//! beside the rest of the window: the host answers when it can, and an answer
//! for a repository or a read that is no longer current is dropped there.
//!
//! While the list cannot be shown the picker says why in one row: reading, no
//! account connected (choosing it connects one), or could not be read
//! (choosing it reads again).

use std::path::PathBuf;

use proofread_extensions::{ForgeCapability, ForgeFailureKind, ForgeWaiting, WaitingReview};
use proofread_git::{RemoteAddress, web_address};
use proofread_remote_client::Alias;

use super::*;

/// What the section remembers: the remotes of the repository it was last read
/// for, or why they could not be read, so a render never reads configuration.
#[derive(Default)]
pub(super) struct WaitingState {
    remotes: Option<(RepositoryKey, Result<Vec<RemoteAddress>, String>)>,
    /// The read of the remotes that is under way, and whose repository it is.
    reading: Option<(RepositoryKey, Task<()>)>,
}

/// Which repository a read of remotes is for: the host (none for this machine)
/// and the path on it. A path alone would take one host's repository for
/// another's.
type RepositoryKey = (Option<Alias>, PathBuf);

impl WaitingState {
    /// What the last read of remotes found, when it was the repository
    /// `key`'s: another repository's remotes say nothing about this one.
    fn read_for(&self, key: Option<&RepositoryKey>) -> Option<&Result<Vec<RemoteAddress>, String>> {
        self.remotes
            .as_ref()
            .filter(|(known, _)| Some(known) == key)
            .map(|(_, remotes)| remotes)
    }

    /// The remotes last read, when they are the repository `key`'s.
    pub(super) fn remotes_of(&self, key: &RepositoryKey) -> Option<&[RemoteAddress]> {
        self.remotes
            .as_ref()
            .filter(|(known, _)| known == key)
            .and_then(|(_, remotes)| remotes.as_deref().ok())
    }

    /// Why the repository `key`'s remotes could not be read, when its last
    /// read failed.
    pub(super) fn remotes_problem(&self, key: &RepositoryKey) -> Option<&str> {
        self.remotes
            .as_ref()
            .filter(|(known, _)| known == key)
            .and_then(|(_, remotes)| remotes.as_ref().err())
            .map(String::as_str)
    }
}

/// Who is asked about the open repository, if anybody.
enum Target {
    /// No remote of the repository is on a host a provider opens links from.
    NoForgeRemote,
    /// The repository's remotes could not be read, and why: its host failed.
    Unreadable(String),
    /// A provider owns the remote's host but does not declare `list`.
    NotListed { title: String },
    /// A provider that lists, and the repository's web address.
    Provider {
        id: String,
        title: String,
        repository: String,
    },
}

impl Proofread {
    /// The provider that owns the open repository's remote, and the repository
    /// as its web address. A remote called `origin` is the one asked first.
    fn waiting_target(&self, cx: &App) -> Option<Target> {
        self.forge_target(ForgeCapability::List, cx)
    }

    /// The provider that owns the open repository's remote and declares
    /// `capability`, with the repository as its web address.
    fn forge_target(&self, capability: ForgeCapability, cx: &App) -> Option<Target> {
        let key = self.repository_key(cx);
        let remotes = match self.waiting.read_for(key.as_ref())? {
            Ok(remotes) => remotes,
            Err(problem) => return Some(Target::Unreadable(problem.clone())),
        };
        let providers = self.extensions.read(cx).forge_providers();
        let mut ordered: Vec<&RemoteAddress> = remotes.iter().collect();
        ordered.sort_by_key(|remote| remote.name != "origin");
        let mut unlisted = None;
        for remote in ordered {
            let Some(address) = web_address(&remote.url) else {
                continue;
            };
            let Some(host) = address
                .strip_prefix("https://")
                .and_then(|rest| rest.split('/').next())
                .map(|authority| {
                    authority
                        .split(':')
                        .next()
                        .unwrap_or(authority)
                        .to_ascii_lowercase()
                })
            else {
                continue;
            };
            let owners = providers
                .iter()
                .filter(|provider| provider.hosts().contains(&host));
            let mut owners: Vec<_> = owners.collect();
            owners.sort_by_key(|provider| !provider.supports(capability));
            match owners.first() {
                Some(provider) if provider.supports(capability) => {
                    return Some(Target::Provider {
                        id: provider.id().to_owned(),
                        title: provider.title().to_owned(),
                        repository: address,
                    });
                }
                Some(provider) => {
                    unlisted.get_or_insert_with(|| provider.title().to_owned());
                }
                None => {}
            }
        }
        Some(match unlisted {
            Some(title) => Target::NotListed { title },
            None => Target::NoForgeRemote,
        })
    }

    /// The open repository's host and path, which name it for a read of its
    /// remotes.
    pub(super) fn repository_key(&self, cx: &App) -> Option<RepositoryKey> {
        let local = self.local.read(cx);
        let summary = local.summary()?;
        Some((local.host().alias().cloned(), summary.path().to_path_buf()))
    }

    /// Read the open repository's remotes in the background, and keep them
    /// when the repository is still the one on screen. With `ask_again`, the provider is asked once they are known, whatever it
    /// was asked before.
    fn read_waiting_remotes(
        &mut self,
        key: RepositoryKey,
        ask_again: bool,
        cx: &mut Context<Self>,
    ) {
        let host = self.local.read(cx).host().clone();
        let path = key.1.clone();
        let task = cx.spawn({
            let key = key.clone();
            async move |this, cx| {
                let remotes = cx
                    .background_spawn(async move { host.read_remotes(&path) })
                    .await;
                this.update(cx, |this, cx| {
                    if this
                        .waiting
                        .reading
                        .as_ref()
                        .is_some_and(|(reading, _)| reading == &key)
                    {
                        this.waiting.reading = None;
                    }
                    if this.repository_key(cx).as_ref() != Some(&key) {
                        return;
                    }
                    this.waiting.remotes = Some((key, remotes));
                    if ask_again
                        && let Some(Target::Provider { id, repository, .. }) =
                            this.waiting_target(cx)
                    {
                        this.extensions.update(cx, |host, cx| {
                            host.request_forge_waiting(&id, &repository, cx)
                        });
                        cx.notify();
                    } else {
                        this.sync_waiting(cx);
                    }
                })
                .ok();
            }
        });
        self.waiting.reading = Some((key, task));
    }

    /// The name of the forge that offers the repository's pull requests.
    pub(super) fn pull_provider_title(&self, cx: &App) -> Option<String> {
        match self.forge_target(ForgeCapability::Pull, cx)? {
            Target::Provider { title, .. } => Some(title),
            _ => None,
        }
    }

    /// The provider and repository (a web address) to ask which pull request
    /// a branch has, when the repository's forge declares `pull`.
    pub(super) fn pull_target(&self, cx: &App) -> Option<(String, String)> {
        match self.forge_target(ForgeCapability::Pull, cx)? {
            Target::Provider { id, repository, .. } => Some((id, repository)),
            _ => None,
        }
    }

    /// Read the open repository's remotes once per repository the window is
    /// showing, and ask the provider about it.
    pub(super) fn note_repository_for_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.repository_key(cx) else {
            return;
        };
        if self.waiting.remotes_of(&key).is_some()
            || self
                .waiting
                .reading
                .as_ref()
                .is_some_and(|(reading, _)| reading == &key)
        {
            return;
        }
        self.read_waiting_remotes(key, false, cx);
        // Until this repository's remotes are read, nothing is asked or shown
        // about the forge of the repository before it.
        self.sync_waiting(cx);
    }

    /// Ask the provider about the open repository when it has not been asked
    /// yet, and let go of an answer that belongs to nothing on screen. Called
    /// wherever what is known may have changed: a repository, a loaded plugin.
    pub(super) fn sync_waiting(&mut self, cx: &mut Context<Self>) {
        match self.waiting_target(cx) {
            Some(Target::Provider { id, repository, .. }) => {
                let current = self
                    .extensions
                    .read(cx)
                    .forge_waiting()
                    .is_some_and(|read| read.provider() == id && read.repository() == repository);
                if !current {
                    self.extensions.update(cx, |host, cx| {
                        host.request_forge_waiting(&id, &repository, cx)
                    });
                }
            }
            _ => self
                .extensions
                .update(cx, |host, cx| host.forget_forge_waiting(cx)),
        }
        cx.notify();
    }

    /// Read the list again: the remotes may have changed too.
    pub(super) fn refresh_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.repository_key(cx) else {
            return;
        };
        // The remotes known now name the repository the provider is asked
        // about at once; the read below only corrects it when they changed.
        let known = self.waiting.remotes_of(&key).is_some();
        if known && let Some(Target::Provider { id, repository, .. }) = self.waiting_target(cx) {
            self.extensions.update(cx, |host, cx| {
                host.request_forge_waiting(&id, &repository, cx)
            });
            cx.notify();
        }
        self.read_waiting_remotes(key, !known, cx);
    }

    /// Why the list cannot be read now, for the palette.
    pub(super) fn waiting_unavailable(&self, cx: &App) -> Option<String> {
        if self.local.read(cx).summary().is_none() {
            return Some("Open a repository first.".to_owned());
        }
        match self.waiting_target(cx) {
            Some(Target::Provider { .. }) => None,
            Some(Target::NotListed { title }) => Some(format!(
                "{title} does not list the pull requests waiting for your review."
            )),
            Some(Target::Unreadable(problem)) => Some(format!(
                "The repository's remotes could not be read. {problem}"
            )),
            _ => Some("This repository has no remote on a forge.".to_owned()),
        }
    }

    /// What the review picker says, as one row under Needs you, while the
    /// pull requests waiting for the reviewer cannot be listed: reading them,
    /// an account to connect, or a read that failed. Choosing it does what it
    /// says. Nothing when the list is read (its rows say it), or when there is
    /// nothing to do about it: no forge remote, or a provider that does not
    /// list.
    pub(super) fn waiting_status_row(&self, cx: &App) -> Option<PickerRow> {
        let row = |label: String, choice: PickerChoice| PickerRow {
            id: "proofread-waiting-status".to_owned(),
            label,
            selected: false,
            hint: None,
            group: None,
            badge: None,
            choice,
        };
        let reading = || {
            row(
                "Reading the pull requests waiting for your review…".to_owned(),
                PickerChoice::Run("refresh-waiting"),
            )
        };
        let (provider, title) = match self.waiting_target(cx)? {
            Target::NoForgeRemote | Target::NotListed { .. } => return None,
            Target::Unreadable(problem) => {
                return Some(row(
                    format!(
                        "Could not read the repository's remotes, so nothing waiting for your \
                         review can be listed: {problem} Try again"
                    ),
                    PickerChoice::Run("refresh-waiting"),
                ));
            }
            Target::Provider { id, title, .. } => (id, title),
        };
        let read = self.extensions.read(cx).forge_waiting();
        let state = read
            .as_ref()
            .filter(|read| read.provider() == provider)
            .map(|read| read.state().clone());
        match state {
            None | Some(ForgeWaiting::Loading) => Some(reading()),
            Some(ForgeWaiting::Loaded(_)) => None,
            Some(ForgeWaiting::Failed(failure)) => Some(match failure.kind() {
                ForgeFailureKind::AccountRequired => row(
                    format!("Connect a {title} account to see the pull requests waiting for you…"),
                    PickerChoice::ConnectAccount(provider),
                ),
                ForgeFailureKind::AccountRejected => row(
                    format!("{} Connect the {title} account again…", failure.message()),
                    PickerChoice::ConnectAccount(provider),
                ),
                _ => row(
                    format!(
                        "Could not read the pull requests waiting for your review: {} Try again",
                        failure.message()
                    ),
                    PickerChoice::Run("refresh-waiting"),
                ),
            }),
        }
    }

    /// The pull requests waiting for the reviewer that have no review in
    /// progress: one that has is under Reviews in progress, and is not listed a
    /// second time here.
    pub(super) fn waiting_reviews(&self, cx: &App) -> Vec<WaitingReview> {
        let read = self.extensions.read(cx).forge_waiting();
        let Some(ForgeWaiting::Loaded(list)) = read.as_ref().map(|read| read.state()) else {
            return Vec::new();
        };
        let started: Vec<String> = self
            .review_entries(cx)
            .into_iter()
            .filter_map(|entry| entry.pull_request_address())
            .collect();
        list.reviews()
            .iter()
            .filter(|review| {
                !started
                    .iter()
                    .any(|address| same_address(address, review.url()))
            })
            .cloned()
            .collect()
    }

    /// The pull requests waiting for the reviewer, as the picker for a pull
    /// request offers them beside the address the reviewer may type.
    pub(super) fn waiting_rows(&self, cx: &App) -> Vec<PickerRow> {
        self.waiting_reviews(cx)
            .into_iter()
            .map(|review| PickerRow {
                id: format!("proofread-waiting-choice/{}", review.number()),
                label: format!(
                    "#{} {} · {}",
                    review.number(),
                    review.title(),
                    review.author()
                ),
                selected: false,
                hint: None,
                group: None,
                badge: None,
                choice: PickerChoice::WaitingPullRequest(review.url().to_owned()),
            })
            .collect()
    }

    /// Ask for an account from the review picker, and read the list once it is
    /// kept.
    pub(super) fn connect_account_for_waiting(
        &mut self,
        provider: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_account_dialog(provider, window, cx);
        if let Some(account) = &mut self.account {
            account.for_waiting = true;
        }
    }
}

/// Whether two pull request addresses name the same one.
fn same_address(left: &str, right: &str) -> bool {
    let plain = |address: &str| {
        address
            .trim()
            .trim_end_matches('/')
            .to_ascii_lowercase()
            .replace("://www.", "://")
    };
    plain(left) == plain(right)
}

#[cfg(test)]
mod read_tests {
    use super::*;

    #[test]
    fn the_remotes_of_another_repository_are_not_this_ones() {
        let first: RepositoryKey = (None, PathBuf::from("/work/first"));
        let second: RepositoryKey = (
            Some(Alias::new("dev").expect("an alias")),
            PathBuf::from("/work/first"),
        );
        let waiting = WaitingState {
            remotes: Some((first.clone(), Ok(Vec::new()))),
            reading: None,
        };
        assert!(waiting.read_for(Some(&first)).is_some());
        assert!(
            waiting.read_for(Some(&second)).is_none(),
            "the same path on another host is another repository"
        );
        assert!(
            waiting.read_for(None).is_none(),
            "nothing open, nothing known"
        );
    }
}
