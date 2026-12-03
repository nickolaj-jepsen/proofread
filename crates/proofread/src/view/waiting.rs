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
//! The section says its state in words: reading, none waiting, no account
//! connected (with a way to connect one), no forge remote, the provider does
//! not list, and could not be read (with a retry).

use std::path::PathBuf;

use proofread_extensions::{ForgeCapability, ForgeFailureKind, ForgeWaiting, WaitingReview};
use proofread_git::{RemoteAddress, read_remotes, web_address};

use super::sidebar::{Entry, NoticeAction, Row, RowAction};
use super::*;

/// What the section remembers: the remotes of the repository it was last read
/// for, so a render never reads configuration.
#[derive(Default)]
pub(super) struct WaitingState {
    remotes: Option<(PathBuf, Vec<RemoteAddress>)>,
}

/// Who is asked about the open repository, if anybody.
enum Target {
    /// No remote of the repository is on a host a provider opens links from.
    NoForgeRemote,
    /// A provider owns the remote's host but does not declare `list`.
    NotListed { title: String },
    /// A provider that lists, and the repository's web address.
    Provider {
        id: String,
        title: String,
        repository: String,
    },
}

const HEADING: &str = "Waiting for your review";

impl Proofread {
    /// The provider that owns the open repository's remote, and the repository
    /// as its web address. A remote called `origin` is the one asked first.
    fn waiting_target(&self, cx: &App) -> Option<Target> {
        let (_, remotes) = self.waiting.remotes.as_ref()?;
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
            owners.sort_by_key(|provider| !provider.supports(ForgeCapability::List));
            match owners.first() {
                Some(provider) if provider.supports(ForgeCapability::List) => {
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

    /// Read the open repository's remotes once per repository the window is
    /// showing, and ask the provider about it.
    pub(super) fn note_repository_for_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .local
            .read(cx)
            .summary()
            .map(|summary| summary.path().to_path_buf())
        else {
            return;
        };
        if self
            .waiting
            .remotes
            .as_ref()
            .is_some_and(|(known, _)| known == &path)
        {
            return;
        }
        let remotes = read_remotes(&path);
        self.waiting.remotes = Some((path, remotes));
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
        let Some(path) = self
            .local
            .read(cx)
            .summary()
            .map(|summary| summary.path().to_path_buf())
        else {
            return;
        };
        let remotes = read_remotes(&path);
        self.waiting.remotes = Some((path, remotes));
        if let Some(Target::Provider { id, repository, .. }) = self.waiting_target(cx) {
            self.extensions.update(cx, |host, cx| {
                host.request_forge_waiting(&id, &repository, cx)
            });
        } else {
            self.sync_waiting(cx);
        }
        cx.notify();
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
            _ => Some("This repository has no remote on a forge.".to_owned()),
        }
    }

    /// The section's entries: the heading with its control, and the rows or the
    /// one sentence that says why there are none.
    pub(super) fn sidebar_waiting_entries(&self, cx: &App) -> Vec<Entry> {
        let mut entries = vec![Entry::Waiting];
        let note =
            |text: String, action: Option<(&'static str, String, NoticeAction)>| Entry::Notice {
                id: "proofread-sidebar-waiting-note",
                text,
                action,
            };
        let busy = |text: &str| Entry::Busy("proofread-sidebar-waiting-note", text.to_owned());
        let (provider, title) = match self.waiting_target(cx) {
            None => {
                entries.push(busy("Reading the repository's remotes"));
                return entries;
            }
            Some(Target::NoForgeRemote) => {
                entries.push(note(
                    "This repository has no remote on a forge, so there is nothing to list here."
                        .to_owned(),
                    None,
                ));
                return entries;
            }
            Some(Target::NotListed { title }) => {
                entries.push(note(
                    format!("{title} does not list the pull requests waiting for your review."),
                    None,
                ));
                return entries;
            }
            Some(Target::Provider { id, title, .. }) => (id, title),
        };
        let retry = ("proofread-sidebar-waiting-retry", "Try again".to_owned());
        let connect = (
            "proofread-sidebar-waiting-connect",
            format!("Connect {title} account…"),
        );
        let read = self.extensions.read(cx).forge_waiting();
        let state = read
            .as_ref()
            .filter(|read| read.provider() == provider)
            .map(|read| read.state().clone());
        match state {
            None | Some(ForgeWaiting::Loading) => {
                entries.push(busy("Reading the pull requests waiting for your review"))
            }
            Some(ForgeWaiting::Failed(failure)) => {
                let message = failure.message();
                entries.push(match failure.kind() {
                    ForgeFailureKind::AccountRequired => note(
                        format!(
                            "Connect a {title} account to see the pull requests waiting for \
                             your review."
                        ),
                        Some((
                            connect.0,
                            connect.1,
                            NoticeAction::ConnectAccount(provider.clone()),
                        )),
                    ),
                    ForgeFailureKind::AccountRejected => note(
                        format!("{message} Connect the account again with a token it accepts."),
                        Some((
                            connect.0,
                            connect.1,
                            NoticeAction::ConnectAccount(provider.clone()),
                        )),
                    ),
                    _ => note(
                        format!(
                            "Could not read the pull requests waiting for your review: {message}"
                        ),
                        Some((retry.0, retry.1, NoticeAction::RefreshWaiting)),
                    ),
                });
            }
            Some(ForgeWaiting::Loaded(list)) => {
                let rows: Vec<Row> = self
                    .waiting_reviews(cx)
                    .iter()
                    .map(|review| Row {
                        id: format!("proofread-sidebar-waiting/{}", review.number()),
                        label: format!("#{} {}", review.number(), review.title()),
                        detail: None,
                        selected: false,
                        indent: false,
                        expanded: None,
                        second_line: Some(review.author().to_owned()),
                        retry: false,
                        action: RowAction::WaitingPullRequest(review.url().to_owned()),
                    })
                    .collect();
                if rows.is_empty() {
                    entries.push(note(
                        if list.reviews().is_empty() {
                            "No pull requests are waiting for your review.".to_owned()
                        } else {
                            "Nothing else is waiting for your review: the pull requests you \
                             have started are under Reviews in progress."
                                .to_owned()
                        },
                        None,
                    ));
                } else {
                    entries.extend(rows.into_iter().map(Entry::Row));
                }
            }
        }
        entries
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

    /// The section's heading and its refresh control.
    pub(super) fn render_waiting_heading(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .pt_3()
            .pb_1()
            .text_size(proofread_theme::SMALL)
            .font_medium()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .id("proofread-sidebar-waiting-heading")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(HEADING)
                    .flex_1()
                    .min_w_0()
                    .child(HEADING),
            )
            .child(
                Button::new("proofread-sidebar-waiting-refresh")
                    .xsmall()
                    .ghost()
                    .flex_shrink_0()
                    .tab_stop(false)
                    .label("Refresh")
                    .accessibility_label("Refresh the pull requests waiting for your review")
                    .tooltip("Refresh the pull requests waiting for your review")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.run_command("refresh-waiting", window, cx);
                    })),
            )
            .into_any_element()
    }

    /// Open a pull request from the list as the typed address would.
    pub(super) fn open_waiting_pull_request(
        &mut self,
        address: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_pull_request(address, window, cx);
    }

    /// Ask for an account from the section, and read the list once it is kept.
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
