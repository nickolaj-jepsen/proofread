//! What the desktop is asked to show while the reviewer is in another window.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, AppContext as _, Context, EventEmitter, Global, SharedString, SystemNotification, Task,
};
use proofread_review_id::ReviewKey;

/// What happens within this time is told as one.
const JOINED: Duration = Duration::from_secs(2);

/// A notification holds a thread until the desktop closes it, and it cannot be
/// taken back, so these are the most: until the window is used again, and in a
/// day.
const MOST_AWAY: usize = 5;
const MOST_A_DAY: usize = 40;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const LINES: usize = 3;
const NAME_LENGTH: usize = 80;

const LAST_AWAY: &str = "No more are sent until you open Proofread.";
const LAST_OF_DAY: &str = "No more are sent today.";

/// How the desktop's notification service reads what it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoticeService {
    pub reads_markup: bool,
}

type Probe = Arc<dyn Fn() -> Result<NoticeService, String> + Send + Sync>;

struct ServiceProbe(Probe);

impl Global for ServiceProbe {}

/// Asks `probe` for the notification service before each notification, as the
/// toolkit does not tell that none took it. It may take its time: it runs in
/// the background.
pub fn probe_notice_service(
    probe: impl Fn() -> Result<NoticeService, String> + Send + Sync + 'static,
    cx: &mut App,
) {
    cx.set_global(ServiceProbe(Arc::new(probe)));
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Commits {
    New(usize),
    /// The forge does not say how many.
    Newer,
    Rewritten,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Happening {
    Requested { what: String, author: String },
    PullRequest { what: String },
    Branch { what: String, commits: Commits },
    Run { plugin: String, finished: bool },
}

impl Happening {
    fn title(&self) -> &'static str {
        match self {
            Self::Requested { .. } => "Your review was requested",
            Self::PullRequest { .. } => "New commits on the pull request",
            Self::Branch {
                commits: Commits::Rewritten,
                ..
            } => "The branch was rewritten",
            Self::Branch { .. } => "New commits on the branch",
            Self::Run { finished: true, .. } => "A plugin run has finished",
            Self::Run { .. } => "A plugin run has failed",
        }
    }

    fn line(&self) -> String {
        match self {
            Self::Requested { what, author } => format!("{}, by {}", plain(what), plain(author)),
            Self::PullRequest { what } => plain(what),
            Self::Branch { what, commits } => match commits {
                Commits::New(1) => format!("{}, 1 commit", plain(what)),
                Commits::New(count) if *count > 1 => format!("{}, {count} commits", plain(what)),
                _ => plain(what),
            },
            Self::Run { plugin, .. } => plain(plugin),
        }
    }
}

/// Something that happened, and what a click on it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) what: Happening,
    /// The repository.
    pub(crate) place: String,
    pub(crate) target: Option<Target>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    PullRequest(String),
    Review(ReviewKey),
}

/// Somebody else chose this text: a single line of it, not too long, without
/// what changes how the text around it reads.
fn plain(text: &str) -> String {
    let is_hidden = |c: char| {
        matches!(
            c,
            '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
    };
    let mut line = String::new();
    let mut length = 0;
    let mut waits = false;
    // Bounded first: what is hidden can be longer than any name.
    for c in text.chars().take(NAME_LENGTH * 16) {
        if c.is_whitespace() || c.is_control() {
            waits = length > 0;
        } else if !is_hidden(c) {
            length += 1 + usize::from(waits);
            if length > NAME_LENGTH {
                line.push('…');
                break;
            }
            if std::mem::take(&mut waits) {
                line.push(' ');
            }
            line.push(c);
        }
    }
    line
}

fn escaped(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            c => safe.push(c),
        }
    }
    safe
}

/// The title holds only Proofread's own words: the rest can be somebody else's.
fn words(notices: &[Notice], last: Option<&str>, service: NoticeService) -> (String, String) {
    let first = notices.first().map_or("", |notice| notice.what.title());
    let are_alike = notices.iter().all(|notice| notice.what.title() == first);
    let are_requests = |notice: &Notice| matches!(notice.what, Happening::Requested { .. });
    let title = match notices.len() {
        0 | 1 => first.to_owned(),
        count if notices.iter().all(are_requests) => {
            format!("{count} pull requests ask for your review")
        }
        _ if are_alike => first.to_owned(),
        count => format!("{count} things have happened"),
    };
    let mut lines: Vec<String> = notices
        .iter()
        .take(LINES)
        .map(|notice| {
            let said = format!("{} · {}", notice.what.line(), plain(&notice.place));
            if are_alike {
                said
            } else {
                format!("{}: {said}", notice.what.title())
            }
        })
        .collect();
    if notices.len() > LINES {
        lines.push(format!("and {} more", notices.len() - LINES));
    }
    lines.extend(last.map(str::to_owned));
    let body = lines.join("\n");
    let body = if service.reads_markup {
        escaped(&body)
    } else {
        body
    };
    (title, body)
}

/// How many may still be sent.
#[derive(Default)]
struct Allowance {
    away: usize,
    sent: VecDeque<Instant>,
}

impl Allowance {
    /// Nothing when none may be sent now, and else what the last one says.
    fn take(&mut self, now: Instant) -> Option<Option<&'static str>> {
        self.sent
            .retain(|then| now.saturating_duration_since(*then) < DAY);
        if self.away >= MOST_AWAY || self.sent.len() >= MOST_A_DAY {
            return None;
        }
        self.away += 1;
        self.sent.push_back(now);
        Some(if self.sent.len() == MOST_A_DAY {
            Some(LAST_OF_DAY)
        } else {
            (self.away == MOST_AWAY).then_some(LAST_AWAY)
        })
    }
}

/// Which pull requests asked for this account's review when last looked.
#[derive(Default)]
pub(crate) struct Requests {
    of: Option<RequestsOf>,
    /// Nothing before the first list, which says what waits already.
    known: Option<BTreeSet<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestsOf {
    pub(crate) provider: String,
    pub(crate) repository: String,
    /// Another account is asked for other reviews.
    pub(crate) account: u64,
}

impl Requests {
    pub(crate) fn forget(&mut self) {
        *self = Self::default();
    }

    /// Whether the account changed under the list that stands: it may still be
    /// what the account before it was told, so it has to be read again.
    pub(crate) fn begin_for_account(&mut self, of: &RequestsOf) -> bool {
        let is_another = self.of.as_ref().is_some_and(|known| {
            known.account != of.account
                && known.provider == of.provider
                && known.repository == of.repository
        });
        if is_another {
            self.of = Some(of.clone());
            self.known = None;
        }
        is_another
    }

    /// The addresses that came since the last list. From a list that is full,
    /// one that is missing may only have been left out.
    pub(crate) fn follow(
        &mut self,
        of: RequestsOf,
        addresses: impl IntoIterator<Item = String>,
        is_full: bool,
    ) -> BTreeSet<String> {
        let listed: BTreeSet<String> = addresses.into_iter().collect();
        if self.of.as_ref() != Some(&of) {
            self.of = Some(of);
            self.known = None;
        }
        let Some(known) = &mut self.known else {
            self.known = Some(listed);
            return BTreeSet::new();
        };
        let new = listed.difference(known).cloned().collect();
        if is_full {
            known.extend(listed);
        } else {
            *known = listed;
        }
        new
    }
}

/// A notification was clicked.
pub(crate) struct Clicked(pub(crate) Option<Target>);

pub(crate) struct Notices {
    is_away: bool,
    waiting: Vec<Notice>,
    sending: Option<Task<()>>,
    allowance: Allowance,
    number: u64,
    targets: VecDeque<(SharedString, Target)>,
    problem: Option<String>,
}

impl EventEmitter<Clicked> for Notices {}

impl Notices {
    pub(crate) fn new(is_active: bool, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        cx.on_system_notification_response(move |response, cx| {
            this.update(cx, |this, cx| {
                let at = this
                    .targets
                    .iter()
                    .position(|(tag, _)| *tag == response.tag);
                let clicked = at.and_then(|at| this.targets.remove(at));
                cx.emit(Clicked(clicked.map(|(_, target)| target)));
            })
            .ok();
        });
        Self {
            is_away: !is_active,
            waiting: Vec::new(),
            sending: None,
            allowance: Allowance::default(),
            number: 0,
            targets: VecDeque::new(),
            problem: None,
        }
    }

    pub(crate) fn set_active(&mut self, is_active: bool) {
        self.is_away = !is_active;
        if is_active {
            self.waiting.clear();
            self.allowance.away = 0;
        }
    }

    /// Why the last one could not be shown.
    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Finds out whether one could be shown.
    pub(crate) fn look_for_service(&mut self, cx: &mut Context<Self>) {
        if self.sending.is_none() {
            self.send_soon(Duration::ZERO, cx);
        }
    }

    /// Told only while the window is not the active one: the reviewer sees it
    /// there otherwise.
    pub(crate) fn say(&mut self, notice: Notice, cx: &mut Context<Self>) {
        if !self.is_away {
            return;
        }
        self.waiting.push(notice);
        if self.sending.is_none() {
            self.send_soon(JOINED, cx);
        }
    }

    fn send_soon(&mut self, after: Duration, cx: &mut Context<Self>) {
        let probe = cx.try_global::<ServiceProbe>().map(|it| it.0.clone());
        self.sending = Some(cx.spawn(async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let service = match probe {
                Some(probe) => cx.background_spawn(async move { probe() }).await,
                None => Ok(NoticeService {
                    reads_markup: cfg!(any(target_os = "linux", target_os = "freebsd")),
                }),
            };
            this.update(cx, |this, cx| this.send(service, cx)).ok();
        }));
    }

    fn send(&mut self, service: Result<NoticeService, String>, cx: &mut Context<Self>) {
        self.sending = None;
        let waiting = std::mem::take(&mut self.waiting);
        let service = match service {
            Ok(service) => service,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        if self.problem.take().is_some() {
            cx.notify();
        }
        if waiting.is_empty() {
            return;
        }
        let Some(last) = self.allowance.take(cx.background_executor().now()) else {
            return;
        };
        let (title, body) = words(&waiting, last, service);
        self.number += 1;
        let tag = SharedString::from(format!("proofread-{}", self.number));
        if let Some(target) = common_target(&waiting) {
            self.targets.truncate(MOST_A_DAY - 1);
            self.targets.push_front((tag.clone(), target));
        }
        cx.show_system_notification(SystemNotification {
            tag,
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
        });
    }
}

fn common_target(notices: &[Notice]) -> Option<Target> {
    let first = notices.first()?.target.as_ref()?;
    let is_common = notices
        .iter()
        .all(|notice| notice.target.as_ref() == Some(first));
    is_common.then(|| first.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: NoticeService = NoticeService {
        reads_markup: false,
    };
    const MARKUP: NoticeService = NoticeService { reads_markup: true };

    fn requested(what: &str) -> Notice {
        Notice {
            what: Happening::Requested {
                what: what.to_owned(),
                author: "ada".to_owned(),
            },
            place: "octo/proofread".to_owned(),
            target: Some(Target::PullRequest(what.to_owned())),
        }
    }

    fn branch(commits: Commits) -> Notice {
        Notice {
            what: Happening::Branch {
                what: "topic into main".to_owned(),
                commits,
            },
            place: "proofread".to_owned(),
            target: None,
        }
    }

    fn run(finished: bool) -> Notice {
        Notice {
            what: Happening::Run {
                plugin: "Rule check".to_owned(),
                finished,
            },
            place: "proofread".to_owned(),
            target: None,
        }
    }

    #[test]
    fn one_notification_says_what_happened_and_where() {
        for (notice, title, body) in [
            (
                requested("#12 A reader"),
                "Your review was requested",
                "#12 A reader, by ada · octo/proofread",
            ),
            (
                branch(Commits::New(2)),
                "New commits on the branch",
                "topic into main, 2 commits · proofread",
            ),
            (
                branch(Commits::Rewritten),
                "The branch was rewritten",
                "topic into main · proofread",
            ),
            (
                run(true),
                "A plugin run has finished",
                "Rule check · proofread",
            ),
            (
                run(false),
                "A plugin run has failed",
                "Rule check · proofread",
            ),
        ] {
            let said = words(&[notice], None, PLAIN);
            assert_eq!(said, (title.to_owned(), body.to_owned()));
        }
    }

    #[test]
    fn several_at_once_are_one_notification() {
        let many: Vec<Notice> = (1..=5).map(|at| requested(&format!("#{at}"))).collect();
        assert_eq!(
            words(&many, None, PLAIN),
            (
                "5 pull requests ask for your review".to_owned(),
                "#1, by ada · octo/proofread\n#2, by ada · octo/proofread\n\
                 #3, by ada · octo/proofread\nand 2 more"
                    .to_owned()
            )
        );
        assert_eq!(common_target(&many), None);
        assert_eq!(
            words(
                &[branch(Commits::New(1)), run(true)],
                Some(LAST_AWAY),
                PLAIN
            ),
            (
                "2 things have happened".to_owned(),
                format!(
                    "New commits on the branch: topic into main, 1 commit · proofread\n\
                     A plugin run has finished: Rule check · proofread\n{LAST_AWAY}"
                )
            )
        );
    }

    #[test]
    fn a_hostile_name_is_one_short_line_that_is_only_text() {
        let hostile =
            "<a href=\"https://bad.example\">\u{202e}x</a>\n\n<b>&\u{7}\0 it's\u{200b}</b>";
        assert_eq!(
            plain(hostile),
            "<a href=\"https://bad.example\">x</a> <b>& it's</b>"
        );
        let (title, body) = words(&[requested(hostile)], None, MARKUP);
        assert_eq!(title, "Your review was requested");
        assert!(body.starts_with("&lt;a href=&quot;https://bad.example&quot;&gt;x&lt;/a&gt; "));
        assert!(!body.contains(['<', '>', '"', '\'', '\n']), "{body}");

        let long = plain(&"é".repeat(5000));
        assert_eq!(long.chars().count(), NAME_LENGTH + 1);
        assert!(long.ends_with('…'));
        let hidden = plain(&format!("{}x", "\u{200b}".repeat(1_000_000)));
        assert_eq!(hidden, "");
        assert_eq!(plain(" \t a \r\n b "), "a b");
        let name = "ab ".repeat(NAME_LENGTH);
        assert!(plain(&name).chars().count() <= NAME_LENGTH + 1);
    }

    #[test]
    fn only_so_many_are_sent_until_the_window_is_used_and_in_a_day() {
        let mut allowance = Allowance::default();
        let start = Instant::now();
        for at in 1..=MOST_AWAY {
            assert_eq!(
                allowance.take(start),
                Some((at == MOST_AWAY).then_some(LAST_AWAY))
            );
        }
        assert_eq!(allowance.take(start), None);
        let mut sent = MOST_AWAY;
        while sent < MOST_A_DAY {
            allowance.away = 0;
            sent += 1;
            let last = (sent == MOST_A_DAY).then_some(LAST_OF_DAY);
            assert_eq!(allowance.take(start), Some(last));
        }
        allowance.away = 0;
        assert_eq!(allowance.take(start + DAY / 2), None);
        assert_eq!(allowance.take(start + DAY), Some(None));
    }

    fn of(repository: &str, account: u64) -> RequestsOf {
        RequestsOf {
            provider: "github".to_owned(),
            repository: repository.to_owned(),
            account,
        }
    }

    #[test]
    fn only_a_request_that_comes_later_is_new() {
        let mut requests = Requests::default();
        let mut follow = |of: RequestsOf, listed: &[&str], is_full| -> Vec<String> {
            let listed = listed.iter().map(|it| (*it).to_owned());
            requests.follow(of, listed, is_full).into_iter().collect()
        };
        assert!(follow(of("a", 1), &["1", "2"], false).is_empty());
        assert_eq!(follow(of("a", 1), &["2", "3"], false), ["3"]);
        assert!(follow(of("a", 1), &["2", "3"], false).is_empty());
        assert_eq!(
            follow(of("a", 1), &["1", "2", "3"], false),
            ["1"],
            "asked again"
        );
        assert!(follow(of("a", 1), &["1", "2"], true).is_empty());
        assert!(
            follow(of("a", 1), &["2", "3"], true).is_empty(),
            "left out of a full list"
        );
        assert!(
            follow(of("b", 1), &["7"], false).is_empty(),
            "another repository"
        );
        assert!(
            follow(of("b", 2), &["8"], false).is_empty(),
            "another account"
        );
        assert_eq!(follow(of("b", 2), &["8", "9"], false), ["9"]);
    }

    #[test]
    fn a_list_read_with_the_account_before_says_nothing_of_this_one() {
        let mut requests = Requests::default();
        let mut follow = |of, listed: &str| {
            let is_another = requests.begin_for_account(&of);
            let new = requests.follow(of, [listed.to_owned()], false);
            (is_another, new.len())
        };
        assert_eq!(follow(of("a", 1), "1"), (false, 0));
        assert_eq!(follow(of("a", 2), "2"), (true, 0));
        assert_eq!(follow(of("a", 2), "3"), (false, 1));
        assert_eq!(follow(of("b", 3), "4"), (false, 0));
    }
}
