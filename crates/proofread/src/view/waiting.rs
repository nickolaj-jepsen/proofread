use std::path::PathBuf;

use proofread_extensions::{ForgeCapability, ForgeFailureKind, ForgeWaiting, WaitingReview};
use proofread_git::{RemoteAddress, web_address};
use proofread_remote_client::Alias;

use super::switcher::ReviewEntry;
use super::*;

#[derive(Default)]
pub(super) struct WaitingState {
    remotes: Option<(RepositoryKey, Result<Vec<RemoteAddress>, String>)>,
    reading: Option<(RepositoryKey, Task<()>)>,
}

type RepositoryKey = (Option<Alias>, PathBuf);

impl WaitingState {
    fn read_for(&self, key: Option<&RepositoryKey>) -> Option<&Result<Vec<RemoteAddress>, String>> {
        self.remotes
            .as_ref()
            .filter(|(known, _)| Some(known) == key)
            .map(|(_, remotes)| remotes)
    }

    pub(super) fn remotes_of(&self, key: &RepositoryKey) -> Option<&[RemoteAddress]> {
        self.remotes
            .as_ref()
            .filter(|(known, _)| known == key)
            .and_then(|(_, remotes)| remotes.as_deref().ok())
    }

    pub(super) fn remotes_problem(&self, key: &RepositoryKey) -> Option<&str> {
        self.remotes
            .as_ref()
            .filter(|(known, _)| known == key)
            .and_then(|(_, remotes)| remotes.as_ref().err())
            .map(String::as_str)
    }
}

enum Target {
    NoForgeRemote,
    Unreadable(String),
    NotListed {
        title: String,
    },
    Provider {
        id: String,
        title: String,
        repository: String,
    },
}

impl Proofread {
    fn waiting_target(&self, cx: &App) -> Option<Target> {
        self.forge_target(ForgeCapability::List, cx)
    }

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

    pub(super) fn repository_key(&self, cx: &App) -> Option<RepositoryKey> {
        let local = self.local.read(cx);
        let summary = local.summary()?;
        Some((local.host().alias().cloned(), summary.path().to_path_buf()))
    }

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

    pub(super) fn pull_provider_title(&self, cx: &App) -> Option<String> {
        match self.forge_target(ForgeCapability::Pull, cx)? {
            Target::Provider { title, .. } => Some(title),
            _ => None,
        }
    }

    pub(super) fn pull_target(&self, cx: &App) -> Option<(String, String)> {
        match self.forge_target(ForgeCapability::Pull, cx)? {
            Target::Provider { id, repository, .. } => Some((id, repository)),
            _ => None,
        }
    }

    pub(super) fn waiting_provider(&self, cx: &App) -> Option<(String, String)> {
        match self.waiting_target(cx)? {
            Target::Provider { id, repository, .. } => Some((id, repository)),
            _ => None,
        }
    }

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
        self.sync_waiting(cx);
    }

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

    pub(super) fn refresh_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.repository_key(cx) else {
            return;
        };
        let known = self.waiting.remotes_of(&key).is_some();
        if known && let Some(Target::Provider { id, repository, .. }) = self.waiting_target(cx) {
            self.extensions.update(cx, |host, cx| {
                host.request_forge_waiting(&id, &repository, cx)
            });
            cx.notify();
        }
        self.read_waiting_remotes(key, !known, cx);
    }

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
        if read.as_ref().is_some_and(|read| read.list().is_some()) {
            return None;
        }
        match state {
            None | Some(ForgeWaiting::Loading) => Some(reading()),
            Some(ForgeWaiting::Loaded(_)) => None,
            Some(ForgeWaiting::Failed(failure)) => Some(match failure.kind() {
                ForgeFailureKind::AccountRequired => row(
                    format!("Connect a {title} account to see the pull requests waiting for you…"),
                    PickerChoice::ConnectAccount(provider),
                ),
                ForgeFailureKind::AccountRejected | ForgeFailureKind::AccountLimited => row(
                    format!("{} Open the {title} account…", failure.message()),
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

    pub(super) fn waiting_reviews(&self, entries: &[ReviewEntry], cx: &App) -> Vec<WaitingReview> {
        let read = self.extensions.read(cx).forge_waiting();
        let Some(list) = read.as_ref().and_then(|read| read.list()) else {
            return Vec::new();
        };
        let started: Vec<String> = entries
            .iter()
            .filter_map(ReviewEntry::pull_request_address)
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

    pub(super) fn waiting_rows(&self, cx: &App) -> Vec<PickerRow> {
        self.waiting_reviews(&self.review_entries(cx), cx)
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
}

pub(super) fn same_address(left: &str, right: &str) -> bool {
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
