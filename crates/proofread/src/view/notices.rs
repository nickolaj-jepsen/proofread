use std::collections::BTreeMap;

use proofread_extensions::{ForgeCapability, ForgeFailureKind, ForgeWaiting, UnseenChecks};
use proofread_preferences::{
    CHECK_PULL_REQUESTS, NOTIFY_BRANCH, NOTIFY_PULL_REQUEST, NOTIFY_REVIEW_REQUESTS, NOTIFY_RUNS,
};
use proofread_workspace_store::SavedSubject;

use super::*;
use crate::notices::{
    Asking, Clicked, Commits, Extent, Happening, Notice, Notices, Requests, RequestsOf, Target,
};
use crate::revisions::{Behind, MoveKind, Origin};

/// How many local checks pass between two looks for review requests: about
/// five minutes.
pub(super) const REQUESTS_EVERY: u32 = 60;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Switches {
    requests: bool,
    pull_request: bool,
    branch: bool,
    runs: bool,
}

pub(super) struct Telling {
    pub(super) notices: Entity<Notices>,
    switches: Switches,
    requests: Requests,
    /// What the forge refused to list: it is not asked again with that account.
    refused: Option<RequestsOf>,
    /// The newest revision of each review that the reviewer was told of, here
    /// or in the window.
    revisions: BTreeMap<ReviewKey, String>,
    _clicks: Subscription,
}

impl Telling {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Proofread>) -> Self {
        let is_active = window.is_window_active();
        let notices = cx.new(|cx| Notices::new(is_active, cx));
        let clicks = cx.subscribe_in(&notices, window, |this, _, Clicked(target), window, cx| {
            window.activate_window();
            this.show_target(target.as_ref(), window, cx);
        });
        Self {
            notices,
            switches: Switches::default(),
            requests: Requests::default(),
            refused: None,
            revisions: BTreeMap::new(),
            _clicks: clicks,
        }
    }
}

/// `octo/proofread` of its address.
fn repository_of(address: &str) -> &str {
    let path = address.split_once("://").map_or(address, |(_, rest)| rest);
    path.split_once('/').map_or(address, |(_, path)| path)
}

impl Proofread {
    pub(super) fn follow_window_activation(&mut self, is_active: bool, cx: &mut Context<Self>) {
        self.telling
            .notices
            .update(cx, |notices, _| notices.set_active(is_active));
        self.extensions
            .update(cx, |host, cx| host.set_window_active(is_active, cx));
    }

    pub(super) fn follow_notice_switches(&mut self, cx: &mut Context<Self>) {
        let preferences = self.preferences.read(cx);
        let checks = preferences.get(&CHECK_PULL_REQUESTS);
        let now = Switches {
            requests: preferences.get(&NOTIFY_REVIEW_REQUESTS),
            pull_request: checks && preferences.get(&NOTIFY_PULL_REQUEST),
            branch: preferences.get(&NOTIFY_BRANCH),
            runs: preferences.get(&NOTIFY_RUNS),
        };
        let unseen = UnseenChecks {
            revisions: now.pull_request,
            waiting: now.requests,
        };
        self.extensions
            .update(cx, |host, cx| host.set_unseen_checks(unseen, cx));
        let before = std::mem::replace(&mut self.telling.switches, now);
        if now.requests && !before.requests {
            self.telling.requests.forget();
            self.telling.refused = None;
            self.ask_for_requests(cx);
        }
        let came_on = [
            (before.requests, now.requests),
            (before.pull_request, now.pull_request),
            (before.branch, now.branch),
            (before.runs, now.runs),
        ];
        if came_on.contains(&(false, true)) {
            self.telling
                .notices
                .update(cx, |notices, cx| notices.look_for_service(cx));
        }
        self.follow_asking(cx);
    }

    /// For the page of the switches, which says why nothing can come.
    pub(super) fn follow_asking(&mut self, cx: &mut Context<Self>) {
        let host = self.extensions.read(cx);
        let asking = match self.waiting_provider(cx) {
            Some((id, _)) if !host.forge_account_connected(&id) => Asking::NoAccount,
            Some((id, repository))
                if self.telling.refused.as_ref()
                    == Some(&self.requests_of(&id, &repository, cx)) =>
            {
                Asking::Refused
            }
            Some(_) => Asking::Goes,
            None => {
                let providers = host.forge_providers().into_iter();
                let mut listing = providers
                    .filter(|it| it.supports(ForgeCapability::List))
                    .peekable();
                if listing.peek().is_some()
                    && listing.all(|it| !host.forge_account_connected(it.id()))
                {
                    Asking::NoAccount
                } else {
                    Asking::Goes
                }
            }
        };
        self.telling
            .notices
            .update(cx, |notices, cx| notices.set_asking(asking, cx));
    }

    /// About every five minutes. What is listed stands until there is an answer.
    pub(super) fn ask_for_requests(&mut self, cx: &mut Context<Self>) {
        if let Some(of) = self.requests_to_ask_for(cx) {
            self.extensions.update(cx, |host, cx| {
                host.poll_forge_waiting(&of.provider, &of.repository, cx);
            });
        }
    }

    /// Only with an account: without one there is nobody to ask about.
    fn requests_to_ask_for(&self, cx: &App) -> Option<RequestsOf> {
        if !self.telling.switches.requests {
            return None;
        }
        let (id, repository) = self.waiting_provider(cx)?;
        let of = self.requests_of(&id, &repository, cx);
        let is_connected = self.extensions.read(cx).forge_account_connected(&id);
        (is_connected && self.telling.refused.as_ref() != Some(&of)).then_some(of)
    }

    fn requests_of(&self, provider: &str, repository: &str, cx: &App) -> RequestsOf {
        RequestsOf {
            provider: provider.to_owned(),
            repository: repository.to_owned(),
            account: self.extensions.read(cx).forge_account_revision(provider),
        }
    }

    pub(super) fn follow_requests(&mut self, cx: &mut Context<Self>) {
        self.tell_of_requests(cx);
        self.follow_asking(cx);
    }

    fn tell_of_requests(&mut self, cx: &mut Context<Self>) {
        if !self.telling.switches.requests {
            return;
        }
        let Some(read) = self.extensions.read(cx).forge_waiting() else {
            return;
        };
        let of = self.requests_of(read.provider(), read.repository(), cx);
        if self.telling.requests.begin_for_account(&of) {
            // What is listed can be of the account before, so it does not stand.
            if let Some(of) = self.requests_to_ask_for(cx) {
                self.extensions.update(cx, |host, cx| {
                    host.request_forge_waiting(&of.provider, &of.repository, cx)
                });
            }
            return;
        }
        let list = match read.state() {
            ForgeWaiting::Loading => return,
            ForgeWaiting::Failed(failure) => {
                if failure.kind() != ForgeFailureKind::Unreachable {
                    self.telling.refused = Some(of);
                }
                return;
            }
            ForgeWaiting::Loaded(list) => list,
        };
        self.telling.refused = None;
        let listed = list.reviews().iter().map(|review| review.url().to_owned());
        let extent = if list.is_incomplete() {
            Extent::Incomplete
        } else if list.is_full() {
            Extent::Full
        } else {
            Extent::Whole
        };
        let new = self.telling.requests.follow(of, listed, extent);
        let place = repository_of(read.repository()).to_owned();
        for review in list.reviews() {
            if new.contains(review.url()) {
                let notice = Notice {
                    what: Happening::Requested {
                        what: format!("#{} {}", review.number(), review.title()),
                        author: review.author().to_owned(),
                    },
                    place: place.clone(),
                    target: Some(Target::PullRequest(review.url().to_owned())),
                };
                self.say(notice, cx);
            }
        }
    }

    /// Runs whenever a check has found something. What is found while the
    /// window is in use stands in it, and is not told again later.
    pub(super) fn tell_of_revision(&mut self, cx: &mut Context<Self>) {
        let Some((origin, commits, tip)) = self.review.revisions.behind().and_then(newer) else {
            return;
        };
        let Some(key) = self.open_review_key(cx) else {
            return;
        };
        if self.telling.revisions.insert(key, tip.clone()) == Some(tip) {
            return;
        }
        let is_on = match origin {
            Origin::Forge => self.telling.switches.pull_request,
            _ => self.telling.switches.branch,
        };
        if !is_on {
            return;
        }
        let Some((what, place, target)) = self.open_review_named(cx) else {
            return;
        };
        let what = match origin {
            Origin::Forge => Happening::PullRequest { what },
            _ => Happening::Branch { what, commits },
        };
        self.say(
            Notice {
                what,
                place,
                target,
            },
            cx,
        );
    }

    pub(super) fn tell_of_run(&mut self, plugin: &str, finished: bool, cx: &mut Context<Self>) {
        if !self.telling.switches.runs {
            return;
        }
        let (place, target) = match self.open_review_named(cx) {
            Some((what, _, target)) => (what, target),
            None => return,
        };
        let plugin = plugin.to_owned();
        self.say(
            Notice {
                what: Happening::Run { plugin, finished },
                place,
                target,
            },
            cx,
        );
    }

    fn say(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.telling
            .notices
            .update(cx, |notices, cx| notices.say(notice, cx));
    }

    /// The name of the open review, its repository, and the way back to it.
    fn open_review_named(&self, cx: &App) -> Option<(String, String, Option<Target>)> {
        let target = self.open_review_key(cx).map(Target::Review);
        if let Some(branch) = &self.review.branch {
            let what = branch::title(branch);
            let local = self.local.read(cx);
            let place = local.summary().map(|summary| summary.repository_name());
            return Some((what, place.unwrap_or_default(), target));
        }
        let saved = self.current_saved_review(cx)?;
        let SavedSubject::PullRequest(pull) = saved.subject() else {
            return None;
        };
        let (repository, number) = pull_request_in(&pull.address)?;
        let what = format!("#{number} {}", pull.title);
        Some((what, repository.to_owned(), target))
    }

    /// Never over something that is written or asked, or while a plugin works on
    /// the open review: its answer would be thrown away.
    fn show_target(
        &mut self,
        target: Option<&Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_busy = window.has_active_dialog(cx)
            || self.settings.is_some()
            || self.picker.is_some()
            || self.composer_open()
            || self.discussion_editor_open()
            || self.finish_is_open(cx)
            || !self.review.analyzers.running_of(None).is_empty()
            || self.review.pending_update.is_some();
        let Some(target) = target.filter(|_| !is_busy) else {
            return;
        };
        match target {
            Target::Review(key) => {
                if self.open_review_key(cx).as_ref() != Some(key) {
                    self.switch_review(key, window, cx);
                }
            }
            Target::PullRequest(address) => {
                if !self.is_open_at(address, cx) {
                    self.submit_pull_request(address.clone(), window, cx);
                }
            }
        }
    }

    fn is_open_at(&self, address: &str, cx: &App) -> bool {
        let saved = self.current_saved_review(cx);
        saved.is_some_and(|saved| match saved.subject() {
            SavedSubject::PullRequest(pull) => waiting::same_address(&pull.address, address),
            SavedSubject::Branch(_) => false,
        })
    }
}

/// Of `https://github.com/octo/proofread/pull/12`: `octo/proofread` and `12`.
fn pull_request_in(address: &str) -> Option<(&str, &str)> {
    let mut parts = repository_of(address.trim_end_matches('/')).rsplitn(3, '/');
    let number = parts.next()?;
    let _kind = parts.next()?;
    Some((parts.next()?, number))
}

/// What is new of the proposed side: the branch it goes into is not what is
/// reviewed.
fn newer(behind: &Behind) -> Option<(Origin, Commits, String)> {
    let side = match behind.origin {
        Origin::Forge => "head",
        Origin::Local => "feature branch",
        Origin::Uncommitted => return None,
    };
    let moved = behind.moves.iter().find(|moved| moved.role == side)?;
    let commits = match moved.kind {
        MoveKind::Commits(count) => Commits::New(count),
        MoveKind::Rewritten => Commits::Rewritten,
        MoveKind::Newer => Commits::Newer,
        MoveKind::Deleted => return None,
    };
    Some((behind.origin, commits, moved.to.clone()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_and_a_number_are_read_from_an_address() {
        assert_eq!(
            pull_request_in("https://github.com/octo/proofread/pull/12/"),
            Some(("octo/proofread", "12"))
        );
        assert_eq!(pull_request_in("nothing"), None);
        assert_eq!(
            repository_of("https://github.com/octo/proofread"),
            "octo/proofread"
        );
    }
}
