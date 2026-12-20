use crate::support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, InputEvent as _, MouseButton, MouseDownEvent,
    MouseUpEvent, Role, SystemNotificationResponse, TestAppContext, VisualTestContext, Window,
};
use proofread::{ExtensionSources, NoticeService, Proofread, StateStore};
use proofread_github_standin::{Discussion, GitHub, PrFile, PullRequest, ReviewComment, Waiting};
use proofread_preferences::{CHECK_PULL_REQUESTS, Key, NOTIFY_BRANCH, NOTIFY_REVIEW_REQUESTS};
use tempfile::TempDir;

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const TOKEN: &str = "ghp_exampleAccessToken0123456789";
const BASE: &str = "1111111111111111111111111111111111111111";
const HEADS: [&str; 3] = [
    "2222222222222222222222222222222222222222",
    "3333333333333333333333333333333333333333",
    "4444444444444444444444444444444444444444",
];

const ALL: &str = r#""notify_review_requests": true, "notify_pull_request": true,
    "notify_branch": true, "notify_runs": true"#;

/// An analyzer that works on and on.
const NEVER_ANSWERS: &str = "never";

const PROBLEM: &str = "proofread-settings-notices-problem";

const REQUESTED: &str = "Your review was requested";

fn pull(number: u64, head: &'static str) -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number,
        title: "Read <b>pull</b> requests & more",
        body: None,
        base_ref: "main",
        base_sha: BASE,
        head_ref: "reader",
        head_sha: head,
        merge_base_sha: BASE,
        files: vec![PrFile {
            path: "src/lib.rs",
            previous: None,
            status: "modified",
            old: Some("fn one() {}\n"),
            new: Some("fn one() {}\nfn two() {}\n"),
        }],
    }
}

fn waits(number: u64, title: &'static str) -> Waiting {
    Waiting {
        number,
        title,
        author: "ada",
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a directory");
    for entry in std::fs::read_dir(from).expect("a directory to read") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy a file");
        }
    }
}

fn workspace(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(name)
}

/// On `branch`, after its tip or the tip of main.
fn commit(repository: &Path, branch: &str, text: &str) {
    let repository = git2::Repository::open(repository).expect("the repository");
    let blob = repository.blob(text.as_bytes()).expect("a blob");
    let mut tree = repository.treebuilder(None).expect("a tree");
    tree.insert("notes.txt", blob, 0o100_644).expect("a file");
    let tree = repository
        .find_tree(tree.write().expect("a tree"))
        .expect("the tree");
    let time = git2::Time::new(1_709_543_520, 0);
    let who = git2::Signature::new("Ada", "ada@example.com", &time).expect("a signature");
    let tip = |branch: &str| {
        let branch = repository.find_branch(branch, git2::BranchType::Local);
        branch.ok()?.get().peel_to_commit().ok()
    };
    let parent = tip(branch).or_else(|| tip("main"));
    let parents: Vec<&git2::Commit> = parent.iter().collect();
    let reference = format!("refs/heads/{branch}");
    repository
        .commit(Some(&reference), &who, &who, text, &tree, &parents)
        .expect("a commit");
}

/// Stands in for the question to the desktop's notification service, which is
/// asked on a thread.
struct Service {
    answers: Arc<AtomicBool>,
    hangs: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
    answered: Arc<AtomicUsize>,
}

impl Service {
    /// One that nobody answers for yet.
    fn of(cx: &mut TestAppContext) -> Self {
        let service = Self {
            answers: Arc::default(),
            hangs: Arc::default(),
            asked: Arc::default(),
            answered: Arc::default(),
        };
        let (answers, hangs) = (service.answers.clone(), service.hangs.clone());
        let (asked, answered) = (service.asked.clone(), service.answered.clone());
        let probe = move || {
            asked.fetch_add(1, Ordering::SeqCst);
            while hangs.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let service = NoticeService {
                reads_markup: false,
            };
            let does_answer = answers.load(Ordering::SeqCst);
            answered.fetch_add(1, Ordering::SeqCst);
            does_answer
                .then_some(service)
                .ok_or("nobody answers".into())
        };
        cx.update(|cx| proofread::probe_notice_service(probe, cx));
        service
    }

    /// Lets time pass until it is asked again, and none while it answers: the
    /// clock of the window is faster than its thread.
    fn await_question(&self, world: &mut World) {
        let before = self.answered.load(Ordering::SeqCst);
        let asked = self.asked.load(Ordering::SeqCst);
        world.until("a question", |it| {
            if self.asked.load(Ordering::SeqCst) == asked {
                it.cx.executor().advance_clock(Duration::from_secs(1));
            }
            self.answered.load(Ordering::SeqCst) > before
        });
    }
}

struct World {
    cx: TestAppContext,
    handle: AnyWindowHandle,
    view: Entity<Proofread>,
    repository: TempDir,
    _root: TempDir,
}

impl World {
    fn new(cx: &mut TestAppContext, github: &GitHub, values: &str) -> Self {
        Self::with_analyzer(cx, github, values, "normal")
    }

    fn with_analyzer(
        cx: &mut TestAppContext,
        github: &GitHub,
        values: &str,
        analyzer: &str,
    ) -> Self {
        cx.executor().allow_parking();
        let root = TempDir::new().expect("a temporary directory");
        let bundled = root.path().join("bundled");
        copy(&workspace("plugins"), &bundled);
        let fixture = bundled.join("analyzer-plugin");
        copy(&workspace("fixtures/analyzer-plugin"), &fixture);
        let main = std::fs::read_to_string(fixture.join("main.js")).expect("the plugin");
        let mode = "const MODE = \"normal\";";
        assert!(main.contains(mode));
        let mut main = main.replace(mode, &format!("const MODE = \"{analyzer}\";"));
        if analyzer == NEVER_ANSWERS {
            let holds = "this.hold = false;";
            assert!(main.contains(holds));
            main = main.replace(holds, "this.hold = true;");
        }
        std::fs::write(fixture.join("main.js"), main).expect("write the plugin");

        let repository = TempDir::new().expect("a temporary repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let git = git2::Repository::init_opts(repository.path(), &options).expect("a repository");
        git.remote("origin", "https://github.com/octo/proofread.git")
            .expect("a remote");
        commit(repository.path(), "main", "one\n");
        commit(repository.path(), "topic", "one\ntwo\n");
        git.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .expect("the working tree");

        cx.update(proofread::init);
        let state = root.path().join("state/workspace.json");
        if !values.is_empty() {
            support::write_preferences(&state, values);
        }
        let sources = ExtensionSources::at(root.path().join("plugins"), root.path().join("data"))
            .with_bundled_dir(bundled)
            .with_forge_api_base("github", github.url());
        let entry = support::Entry::State(sources, Some(StateStore::at(state)));
        let (handle, view) = support::open_app(cx, entry);
        let mut world = Self {
            cx: cx.clone(),
            handle,
            view,
            repository,
            _root: root,
        };
        world.come_back();
        assert!(world.is_active());
        world
    }

    fn draw(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
    }

    fn act<T>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> T) -> T {
        let done = self
            .cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .expect("act in the window");
        self.draw();
        done
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            self.draw();
            if done(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("not within 30 s: {what}");
    }

    fn shows(&mut self, id: &str) -> bool {
        self.act(|window, _| window.try_find(id.to_owned()).is_some())
    }

    fn label(&mut self, id: &str) -> Option<String> {
        self.act(|window, _| {
            let element = window.try_find(id.to_owned())?;
            element.label().map(str::to_owned)
        })
    }

    fn connect(&mut self, token: &str) {
        let view = self.view.clone();
        self.act(|_, cx| {
            let host = view.read(cx).extensions().clone();
            host.update(cx, |host, _| {
                host.keep_forge_account_unchecked("github", token)
            })
        })
        .expect("keep the account");
    }

    fn open_repository(&mut self) {
        let path = self.repository.path().to_string_lossy().into_owned();
        self.act(|window, cx| support::run_command(window, cx, "switch repository"));
        self.act(|window, cx| {
            support::click_picker_input(window, cx);
            window.input(&path, cx);
            window.click("proofread-repository-open", cx);
        });
        self.until("the repository", |it| {
            it.act(|window, _| support::can_compare(window))
        });
    }

    fn review_branch(&mut self) {
        self.open_repository();
        self.act(support::start_comparison);
        for id in [
            "proofread-branch-target/refs/heads/main",
            "proofread-branch-feature/refs/heads/topic",
        ] {
            self.until(id, |it| it.shows(id));
            self.act(|window, cx| window.click(id, cx));
        }
        self.until("the review", |it| {
            it.shows("proofread-file-indicator") && it.shows("proofread-branch-title")
        });
    }

    fn review_pull_request(&mut self) {
        self.act(|window, cx| window.press("secondary-shift-p", cx));
        self.act(|window, cx| {
            window.input(PR_URL, cx);
            window.press("enter", cx);
        });
        self.until("the pull request", |it| {
            it.shows("proofread-review-title") && it.shows("proofread-file-indicator")
        });
    }

    fn set(&mut self, key: &'static Key<bool>, is_on: bool) {
        let view = self.view.clone();
        self.act(|_, cx| {
            let preferences = view.read(cx).preferences().clone();
            preferences.update(cx, |it, cx| it.set(key, &is_on, cx));
        });
    }

    fn leave(&mut self) {
        VisualTestContext::from_window(self.handle, &self.cx).deactivate_window();
        assert!(!self.is_active());
    }

    fn come_back(&mut self) {
        self.act(|window, _| window.activate_window());
    }

    /// As the clock of the window counts them.
    fn pass(&mut self, seconds: u64) {
        for _ in 0..seconds.div_ceil(5) {
            self.cx.executor().advance_clock(Duration::from_secs(5));
            self.draw();
        }
    }

    fn sent(&self) -> Vec<(String, String)> {
        let sent = self.cx.shown_system_notifications().into_iter();
        sent.map(|it| (it.title.to_string(), it.body.to_string()))
            .collect()
    }

    /// Lets time pass until so many have been sent.
    fn await_sent(&mut self, count: usize) -> Vec<(String, String)> {
        self.until(&format!("{count} notifications"), |it| {
            it.cx.executor().advance_clock(Duration::from_secs(1));
            it.sent().len() >= count
        });
        let sent = self.sent();
        assert_eq!(sent.len(), count, "{sent:?}");
        sent
    }

    /// Long enough for the answer to a request of the forge, which is real.
    fn quiet_for(&mut self, seconds: u64) {
        let sent = self.sent().len();
        self.pass(seconds);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(10));
            self.draw();
        }
        self.pass(5);
        assert_eq!(self.sent().len(), sent, "{:?}", self.sent());
    }

    fn click_last(&mut self) {
        let last = self.cx.shown_system_notifications().pop();
        let response = SystemNotificationResponse {
            tag: last.expect("a notification").tag,
            action_id: None,
        };
        self.cx.simulate_system_notification_response(response);
        self.draw();
    }

    fn is_active(&mut self) -> bool {
        self.act(|window, _| window.is_window_active())
    }

    fn unseen_answers(&mut self) -> usize {
        let view = self.view.clone();
        self.act(|_, cx| {
            let host = view.read(cx).extensions().clone();
            host.read(cx).unseen_answers(cx)
        })
    }

    /// Until the list of review requests has been asked for again.
    fn await_search(&mut self, github: &GitHub) {
        let before = searches(github);
        self.until("another list", |it| {
            it.pass(60);
            searches(github) > before
        });
    }

    fn about_requests(&mut self) -> String {
        self.act(|window, _| {
            let row = window.find("proofread-setting-field/notify-review-requests");
            row.description().unwrap_or_default().to_owned()
        })
    }

    fn open_page(&mut self, setting: &str) {
        self.act(|window, cx| window.press("secondary-k", cx));
        self.act(|window, cx| window.input(&format!("Settings: notify me of {setting}"), cx));
        self.act(|window, cx| window.press("enter", cx));
        self.until("the settings", |it| it.shows("proofread-settings-pages"));
    }

    /// Without a frame after it: the test helpers draw one at once, which a
    /// hidden window does not.
    fn click_undrawn(&mut self, id: &str) {
        self.act(|window, cx| {
            let position = window.find(id.to_owned()).bounds().center();
            let down = MouseDownEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            };
            let up = MouseUpEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
        });
    }

    fn run_analyzer(&mut self) {
        self.act(|window, cx| support::run_command(window, cx, "run an analyzer"));
        let run = "proofread-analyzer-run/example-analyzer";
        self.until(run, |it| it.shows(run));
        self.act(|window, cx| window.click(run, cx));
    }
}

fn owned(title: &str, body: &str) -> (String, String) {
    (title.to_owned(), body.to_owned())
}

/// A body as the desktop's own service is sent it: only the one of Linux
/// reads markup, so only there are somebody else's words escaped.
fn owned_from_others(title: &str, body: &str) -> (String, String) {
    if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
        return owned(title, body);
    }
    let escaped = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;");
    owned(title, &escaped)
}

fn searches(github: &GitHub) -> usize {
    let received = github.received();
    let searches = received
        .iter()
        .filter(|it| it.target.starts_with("/search/issues"));
    searches.count()
}

#[gpui_kit::test]
fn new_commits_on_the_branch_are_told_once_and_only_in_another_window(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let mut world = World::new(cx, &github, ALL);
    world.review_branch();
    let repository = world.repository.path().to_owned();

    commit(&repository, "topic", "one\ntwo\nthree\n");
    world.until("the window says it", |it| {
        it.pass(5);
        it.shows("proofread-revision-notice")
    });
    world.quiet_for(10);
    world.leave();
    world.quiet_for(30);
    assert_eq!(world.sent(), [], "the window has said it");

    commit(&repository, "topic", "one\ntwo\nthree\nfour\n");
    let place = repository.file_name().unwrap().to_string_lossy();
    let body = format!("topic into main, 2 commits · {place}");
    assert_eq!(
        world.await_sent(1),
        [owned("New commits on the branch", &body)]
    );
    world.quiet_for(30);

    let git = git2::Repository::open(&repository).unwrap();
    let main = git.revparse_single("main").unwrap().id();
    git.reference("refs/heads/topic", main, true, "start again")
        .unwrap();
    commit(&repository, "topic", "another\n");
    let sent = world.await_sent(2);
    assert_eq!(
        sent[1],
        owned(
            "The branch was rewritten",
            &format!("topic into main · {place}")
        )
    );
    commit(&repository, "main", "one\nzero\n");
    world.quiet_for(30);
}

#[gpui_kit::test]
fn nothing_is_sent_before_a_switch_is_turned_on(cx: &mut TestAppContext) {
    let github = GitHub::serving([]).with_waiting("octo", "proofread", vec![]);
    let mut world = World::new(cx, &github, "");
    world.connect(TOKEN);
    world.review_branch();
    let repository = world.repository.path().to_owned();
    world.leave();
    world.until("the first list", |_| searches(&github) > 0);
    world.quiet_for(5);
    let asked = searches(&github);
    let answers = world.unseen_answers();
    github.set_waiting("octo", "proofread", vec![waits(13, "Later")]);
    commit(&repository, "topic", "one\ntwo\nthree\n");
    world.quiet_for(320);
    assert_eq!(searches(&github), asked, "the forge is not asked");
    assert_eq!(world.unseen_answers(), answers, "nor its plugin");

    world.set(&NOTIFY_BRANCH, true);
    world.quiet_for(10);
    commit(&repository, "topic", "one\ntwo\nthree\nfour\n");
    world.await_sent(1);
}

#[gpui_kit::test]
fn new_commits_on_the_pull_request_are_told_once_for_each_head(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull(12, HEADS[0])]);
    let mut world = World::new(cx, &github, ALL);
    world.review_pull_request();
    world.leave();
    world.quiet_for(70);
    let before = world.unseen_answers();
    github.advance(pull(12, HEADS[1]));
    world.pass(60);
    let told = owned_from_others(
        "New commits on the pull request",
        "#12 Read <b>pull</b> requests & more · octo/proofread",
    );
    assert_eq!(world.await_sent(1)[0], told);
    assert!(world.unseen_answers() > before, "asked without a frame");
    world.quiet_for(130);
    github.advance(pull(12, HEADS[2]));
    world.pass(60);
    assert_eq!(world.await_sent(2)[1], told);

    world.click_last();
    assert!(world.is_active());
    let after = world.unseen_answers();
    world.pass(130);
    assert_eq!(
        world.unseen_answers(),
        after,
        "a window in use is asked as it is drawn"
    );
}

#[gpui_kit::test]
fn without_the_check_of_pull_requests_none_is_made_or_told(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull(12, HEADS[0])]);
    let mut world = World::new(cx, &github, ALL);
    world.set(&CHECK_PULL_REQUESTS, false);
    world.review_pull_request();
    world.leave();
    github.advance(pull(12, HEADS[1]));
    github.clear_received();
    world.quiet_for(130);
    let received = github.received();
    let checks = received.iter().filter(|it| it.target.contains("/pulls/12"));
    assert_eq!(checks.count(), 0, "{received:?}");

    world.open_page("new commits on a pull request");
    let field = "proofread-setting-field/notify-pull-request";
    let said = world.act(|window, _| window.find(field).description().map(str::to_owned));
    assert_eq!(
        said.as_deref(),
        Some(
            "Sends nothing while “Check an open pull request for new commits” is off, under \
             Reviewing."
        )
    );
}

#[gpui_kit::test]
fn a_pull_request_found_to_be_behind_as_it_opens_is_told_only_if_it_is_checked(
    cx: &mut TestAppContext,
) {
    for is_checked in [false, true] {
        let github = GitHub::serving([pull(12, HEADS[0])]);
        let mut world = World::new(&mut cx.new_app(), &github, ALL);
        world.set(&CHECK_PULL_REQUESTS, is_checked);
        world.review_pull_request();
        world.review_branch();
        github.advance(pull(12, HEADS[1]));
        world.act(|window, cx| support::run_command(window, cx, "switch review"));
        world
            .cx
            .update_window(world.handle, |_, window, cx| {
                support::click_review_row(window, cx, "#12");
            })
            .expect("choose the review");
        // Before anything of it can have been read.
        VisualTestContext::from_window(world.handle, &world.cx).deactivate_window();
        world.until("it is behind", |it| it.shows("proofread-revision-notice"));
        assert!(!world.is_active());
        if is_checked {
            world.await_sent(1);
        } else {
            world.quiet_for(30);
        }
    }
}

#[gpui_kit::test]
fn a_review_request_that_comes_later_is_told_once(cx: &mut TestAppContext) {
    let waiting = vec![waits(13, "There before")];
    let github = GitHub::serving([]).with_waiting("octo", "proofread", waiting.clone());
    let mut world = World::new(cx, &github, ALL);
    world.connect(TOKEN);
    world.open_repository();
    world.until("the first list", |_| searches(&github) > 0);
    world.leave();
    world.quiet_for(310);
    let asked = searches(&github);

    let mut more = waiting;
    more.push(waits(14, "<a href='https://bad.example'>Free</a>\nmoney"));
    github.set_waiting("octo", "proofread", more.clone());
    let before = world.unseen_answers();
    world.quiet_for(200);
    assert_eq!(searches(&github), asked, "not asked so soon");
    world.pass(100);
    assert_eq!(
        world.await_sent(1),
        [owned_from_others(
            REQUESTED,
            "#14 <a href='https://bad.example'>Free</a> money, by ada · octo/proofread"
        )]
    );
    assert!(world.unseen_answers() > before, "asked without a frame");
    world.quiet_for(310);

    more.extend([waits(15, "Two"), waits(16, "Three")]);
    github.set_waiting("octo", "proofread", more);
    world.pass(300);
    assert_eq!(
        world.await_sent(2)[1],
        owned(
            "2 pull requests ask for your review",
            "#15 Two, by ada · octo/proofread\n#16 Three, by ada · octo/proofread"
        )
    );
}

#[gpui_kit::test]
fn a_request_that_an_incomplete_list_leaves_out_is_not_told_when_it_is_back(
    cx: &mut TestAppContext,
) {
    let all = vec![waits(13, "One"), waits(14, "Two")];
    let github = GitHub::serving([]).with_waiting("octo", "proofread", vec![waits(13, "One")]);
    github.leave_waiting_incomplete(true);
    let mut world = World::new(cx, &github, ALL);
    world.connect(TOKEN);
    world.open_repository();
    world.until("the first list", |_| searches(&github) > 0);
    world.leave();
    world.quiet_for(5);
    github.set_waiting("octo", "proofread", all.clone());
    github.leave_waiting_incomplete(false);
    world.quiet_for(310);

    for _ in 0..2 {
        github.set_waiting("octo", "proofread", vec![waits(13, "One")]);
        github.leave_waiting_incomplete(true);
        world.quiet_for(310);
    }
    github.set_waiting("octo", "proofread", all.clone());
    github.leave_waiting_incomplete(false);
    world.quiet_for(310);

    let mut more = all;
    more.push(waits(15, "Three"));
    github.set_waiting("octo", "proofread", more);
    world.pass(300);
    world.await_sent(1);
}

#[gpui_kit::test]
fn what_waits_stays_in_the_window_while_it_is_asked_for_again(cx: &mut TestAppContext) {
    let waiting = vec![waits(13, "One"), waits(14, "Two")];
    let github = GitHub::serving([]).with_waiting("octo", "proofread", waiting);
    let mut world = World::new(cx, &github, ALL);
    world.connect(TOKEN);
    world.open_repository();
    let says = |it: &mut World| it.label("proofread-review-switch").unwrap_or_default();
    world.until("the first list", |it| says(it) == "Reviews · 2 need you");

    let asked = searches(&github);
    github.delay_waiting("octo", "proofread", Duration::from_millis(300));
    world.until("it is asked again", |it| {
        it.pass(5);
        assert_eq!(says(it), "Reviews · 2 need you");
        searches(&github) > asked
    });
    for _ in 0..40 {
        assert_eq!(says(&mut world), "Reviews · 2 need you");
        std::thread::sleep(Duration::from_millis(10));
    }
    github.delay_waiting("octo", "proofread", Duration::ZERO);
    github.fail_waiting(Some(503));
    world.await_search(&github);
    world.quiet_for(5);
    assert_eq!(says(&mut world), "Reviews · 2 need you", "the last known");
    github.fail_waiting(Some(401));
    world.await_search(&github);
    world.until("the account is refused", |it| says(it) == "Reviews");
}

#[gpui_kit::test]
fn what_waits_when_the_switch_is_turned_on_or_the_account_changes_is_not_told(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([]).with_waiting("octo", "proofread", vec![waits(13, "One")]);
    let mut world = World::new(cx, &github, "");
    world.connect(TOKEN);
    world.open_repository();
    world.until("the first list", |_| searches(&github) > 0);
    world.leave();
    world.quiet_for(5);
    github.set_waiting(
        "octo",
        "proofread",
        vec![waits(13, "One"), waits(14, "Two")],
    );
    world.set(&NOTIFY_REVIEW_REQUESTS, true);
    world.quiet_for(310);

    let others = vec![waits(20, "Of another"), waits(21, "Account")];
    github.set_waiting("octo", "proofread", others);
    world.connect("ghp_anotherAccessToken0123456789");
    world.quiet_for(620);
}

#[gpui_kit::test]
fn a_refused_account_is_not_asked_with_again(cx: &mut TestAppContext) {
    let github = GitHub::serving([]).with_waiting("octo", "proofread", vec![]);
    let mut world = World::new(cx, &github, ALL);
    github.fail_waiting(Some(401));
    world.open_repository();
    world.until("the first refusal", |_| searches(&github) > 0);
    world.leave();
    world.quiet_for(5);
    github.clear_received();
    world.quiet_for(310);
    assert_eq!(searches(&github), 0, "there is nobody to ask for");

    world.connect(TOKEN);
    world.pass(300);
    world.until("the refusal", |_| searches(&github) > 0);
    world.quiet_for(5);
    let asked = searches(&github);
    world.quiet_for(620);
    assert_eq!(searches(&github), asked, "refused once");

    github.fail_waiting(None);
    world.connect("ghp_anotherAccessToken0123456789");
    world.quiet_for(310);
    assert!(
        searches(&github) > asked,
        "another account is another matter"
    );
    github.set_waiting("octo", "proofread", vec![waits(13, "One")]);
    world.pass(300);
    world.await_sent(1);
}

#[gpui_kit::test]
fn any_refusal_ends_the_asking_and_a_failure_does_not(cx: &mut TestAppContext) {
    let github = GitHub::serving([]).with_waiting("octo", "proofread", vec![]);
    let mut world = World::new(cx, &github, ALL);
    world.open_repository();
    world.open_page("review requests");
    assert_eq!(
        world.about_requests(),
        "Sends nothing until you connect an account, under Accounts."
    );
    for status in [422, 404] {
        github.fail_waiting(Some(status));
        world.connect(&format!("ghp_example{status}AccessToken0123456789"));
        world.await_search(&github);
        world.quiet_for(5);
        let asked = searches(&github);
        world.quiet_for(620);
        assert_eq!(searches(&github), asked, "refused with {status}");
        assert_eq!(
            world.about_requests(),
            "Sends nothing: the account was refused for this repository. See Accounts."
        );
    }
    github.fail_waiting(Some(503));
    world.connect(TOKEN);
    world.await_search(&github);
    world.await_search(&github);
    assert_eq!(world.about_requests(), "In the repository you have open.");
}

#[gpui_kit::test]
fn a_finished_run_is_told_only_in_another_window(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let mut world = World::new(cx, &github, ALL);
    world.review_branch();
    world.run_analyzer();
    world.until("it has finished", |it| {
        it.label("proofread-analyzer-status").is_some()
    });
    world.quiet_for(10);
    world.leave();
    world.quiet_for(10);

    let before = world.unseen_answers();
    world.click_undrawn("proofread-analyzer-run/example-analyzer");
    assert_eq!(
        world.await_sent(1),
        [owned(
            "A plugin run has finished",
            "Example analyzer · topic into main"
        )]
    );
    assert!(world.unseen_answers() > before, "answered without a frame");
    world.quiet_for(60);
}

#[gpui_kit::test]
fn a_failed_run_is_told_without_its_reason(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let mut world = World::with_analyzer(cx, &github, ALL, "throw");
    world.review_branch();
    world.leave();
    world.run_analyzer();
    assert_eq!(
        world.await_sent(1),
        [owned(
            "A plugin run has failed",
            "Example analyzer · topic into main"
        )]
    );
}

#[gpui_kit::test]
fn several_things_at_once_are_one_notification_and_few_are_sent(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let mut world = World::new(cx, &github, ALL);
    world.review_branch();
    let repository = world.repository.path().to_owned();
    world.leave();
    let mut text = "one\ntwo\n".to_owned();
    let mut advance = |world: &mut World| {
        text.push_str("more\n");
        commit(&repository, "topic", &text);
        world.pass(15);
    };
    for count in 1..=5 {
        advance(&mut world);
        world.await_sent(count);
    }
    let last = world.sent().pop().unwrap().1;
    assert!(
        last.ends_with("\nNo more are sent until you open Proofread."),
        "{last}"
    );
    advance(&mut world);
    world.quiet_for(10);
    world.come_back();
    world.leave();
    world.quiet_for(10);
    advance(&mut world);
    world.await_sent(6);
}

#[gpui_kit::test]
fn a_click_opens_the_review_that_was_asked_for(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull(12, HEADS[0])]).with_waiting("octo", "proofread", vec![]);
    let mut world = World::new(cx, &github, ALL);
    world.connect(TOKEN);
    world.open_repository();
    world.until("the first list", |_| searches(&github) > 0);
    world.leave();
    world.quiet_for(5);
    let asked = vec![waits(12, "Read pull requests")];
    github.set_waiting("octo", "proofread", asked);
    world.pass(300);
    world.await_sent(1);
    world.click_last();
    world.until("the pull request", |it| it.shows("proofread-review-title"));
    assert!(world.is_active());
}

#[gpui_kit::test]
fn a_click_takes_nothing_away_from_what_is_written(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull(12, HEADS[0])]).with_waiting("octo", "proofread", vec![]);
    let mut world = World::new(cx, &github, ALL);
    world.connect(TOKEN);
    world.review_branch();
    world.act(|window, cx| window.press("shift-c", cx));
    world.act(|window, cx| window.input("half a thought", cx));
    world.leave();
    world.quiet_for(5);
    let asked = vec![waits(12, "Read pull requests")];
    github.set_waiting("octo", "proofread", asked);
    world.pass(300);
    world.await_sent(1);
    world.click_last();
    assert!(world.is_active());
    world.quiet_for(5);
    assert!(world.shows("proofread-branch-title"));
    let written = world.act(|window, _| {
        let inputs = window.find_all_by_role(Role::MultilineTextInput);
        let of_finding = inputs.iter().find(|it| it.label() == Some("Finding text"));
        of_finding.and_then(|it| it.value().map(str::to_owned))
    });
    assert_eq!(written.as_deref(), Some("half a thought"));
}

type Act = fn(&mut World);

/// What is open, how to open it, whether it is, and how to close it.
type Open = (&'static str, Act, fn(&mut World) -> bool, Act);

#[gpui_kit::test]
fn a_click_leaves_what_is_open_as_it_is(cx: &mut TestAppContext) {
    let github = GitHub::serving([]).with_waiting("octo", "proofread", vec![]);
    let mut world = World::with_analyzer(cx, &github, ALL, NEVER_ANSWERS);
    world.connect(TOKEN);
    world.review_branch();
    let escape: Act = |it| it.act(|window, cx| window.press("escape", cx));
    let cases: [Open; 4] = [
        (
            "the settings",
            |it| it.open_page("review requests"),
            |it| it.shows("proofread-settings-pages"),
            escape,
        ),
        (
            "a dialog",
            |it| it.act(|window, cx| window.press("secondary-k", cx)),
            |it| it.act(|window, cx| window.has_active_dialog(cx)),
            escape,
        ),
        (
            "the Finish panel",
            |it| it.act(|window, cx| window.press("s", cx)),
            |it| it.shows("proofread-finish"),
            escape,
        ),
        (
            "a run that works",
            |it| {
                // A run is given up after 120 s, before the next list is due.
                it.pass(240);
                it.run_analyzer();
                assert!(!it.act(|window, cx| window.has_active_dialog(cx)));
            },
            |it| {
                let status = it.label("proofread-analyzer-run/example-analyzer");
                status.is_some_and(|status| status.contains("already running"))
            },
            |_| {},
        ),
    ];
    let mut waiting = Vec::new();
    for (at, (what, open, is_open, close)) in cases.into_iter().enumerate() {
        open(&mut world);
        assert!(is_open(&mut world), "{what}");
        world.leave();
        world.quiet_for(5);
        waiting.push(waits(20 + at as u64, "Read this"));
        github.set_waiting("octo", "proofread", waiting.clone());
        world.until("it is sent", |it| {
            it.pass(10);
            it.sent().len() > at
        });
        world.await_sent(at + 1);
        world.click_last();
        assert!(world.is_active());
        world.quiet_for(5);
        assert!(world.shows("proofread-branch-title"), "{what}");
        assert!(is_open(&mut world), "{what}");
        close(&mut world);
    }
}

#[gpui_kit::test]
fn a_click_leaves_a_reply_that_is_written(cx: &mut TestAppContext) {
    let comment = ReviewComment {
        id: 1001,
        in_reply_to: None,
        path: "src/lib.rs",
        line: Some(2),
        original_line: 2,
        side: "RIGHT",
        commit: HEADS[0],
        original_commit: HEADS[0],
        subject: "line",
        author: "grace",
        body: "Why two?",
        created_at: "2026-01-02T03:04:05Z",
    };
    let discussion = Discussion {
        review_comments: vec![comment],
        ..Discussion::default()
    };
    let github = GitHub::serving([pull(12, HEADS[0])])
        .with_waiting("octo", "proofread", vec![])
        .with_discussion("octo", "proofread", 12, discussion);
    let mut world = World::new(cx, &github, ALL);
    world.connect(TOKEN);
    world.open_repository();
    world.review_pull_request();
    let reply = "proofread-thread-reply/github/1001";
    world.until("the thread", |it| it.shows(reply));
    world.act(|window, cx| window.click(reply, cx));
    world.act(|window, cx| window.input("half a thought", cx));
    world.leave();
    world.quiet_for(5);
    github.set_waiting("octo", "proofread", vec![waits(14, "Another")]);
    world.pass(300);
    world.await_sent(1);
    world.click_last();
    assert!(world.is_active());
    world.quiet_for(5);
    assert!(world.shows("proofread-reply-editor"));
}

#[gpui_kit::test]
fn the_page_says_when_no_notification_could_be_sent(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let service = Service::of(cx);
    let mut world = World::new(cx, &github, "");
    world.review_branch();
    world.open_page("new commits on a branch");
    assert!(!world.shows(PROBLEM), "nothing was to be sent");
    let switch = "proofread-setting/notify-branch";
    world.act(|window, cx| window.click(switch, cx));
    let says = |it: &mut World| it.label(PROBLEM);
    world.until("the problem", |it| says(it).is_some());
    assert_eq!(
        says(&mut world).as_deref(),
        Some("Nothing can be sent: nobody answers.")
    );
    world.act(|window, cx| window.click(switch, cx));
    assert!(!world.shows(PROBLEM), "nothing is to be sent");
    world.act(|window, cx| window.click(switch, cx));
    world.until("the problem again", |it| it.shows(PROBLEM));

    world.leave();
    let repository = world.repository.path().to_owned();
    commit(&repository, "topic", "one\ntwo\nthree\n");
    service.await_question(&mut world);
    world.quiet_for(20);
    service.answers.store(true, Ordering::SeqCst);
    commit(&repository, "topic", "one\ntwo\nthree\nfour\n");
    service.await_question(&mut world);
    world.until("it is sent", |it| it.sent().len() == 1);
    assert!(!world.shows(PROBLEM));
}

#[gpui_kit::test]
fn the_page_looks_for_the_service_again_when_it_is_opened_or_come_back_to(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let service = Service::of(cx);
    let mut world = World::new(cx, &github, ALL);
    for comes_back in [false, true] {
        service.answers.store(false, Ordering::SeqCst);
        world.open_page("review requests");
        world.until("the problem", |it| it.shows(PROBLEM));
        service.answers.store(true, Ordering::SeqCst);
        if comes_back {
            world.leave();
            world.come_back();
        } else {
            world.act(|window, cx| window.press("escape", cx));
            world.open_page("review requests");
        }
        world.until("it is gone", |it| !it.shows(PROBLEM));
        world.act(|window, cx| window.press("escape", cx));
    }
}

#[gpui_kit::test]
fn a_service_that_hangs_is_given_up_and_used_again_once_it_answers(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let service = Service::of(cx);
    service.answers.store(true, Ordering::SeqCst);
    service.hangs.store(true, Ordering::SeqCst);
    let mut world = World::new(cx, &github, ALL);
    world.review_branch();
    world.pass(10);
    world.open_page("new commits on a branch");
    world.until("it is given up", |it| {
        it.pass(5);
        it.shows(PROBLEM)
    });
    assert_eq!(
        world.label(PROBLEM).as_deref(),
        Some("Nothing can be sent: the notification service did not answer.")
    );
    world.leave();
    let repository = world.repository.path().to_owned();
    commit(&repository, "topic", "one\ntwo\nthree\n");
    world.quiet_for(30);
    assert_eq!(service.asked.load(Ordering::SeqCst), 1, "one thread waits");

    service.hangs.store(false, Ordering::SeqCst);
    world.until("it has answered", |_| {
        service.answered.load(Ordering::SeqCst) == 1
    });
    commit(&repository, "topic", "one\ntwo\nthree\nfour\n");
    service.await_question(&mut world);
    world.until("it is sent", |it| it.sent().len() == 1);
    assert!(!world.shows(PROBLEM));
}

#[gpui_kit::test]
fn the_search_finds_the_switches(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let mut world = World::new(cx, &github, "");
    for words in ["notif", "notify"] {
        world.act(|window, cx| window.press("secondary-,", cx));
        world.act(|window, cx| window.input(words, cx));
        world.cx.executor().advance_clock(Duration::from_secs(1));
        for id in [
            "notify-review-requests",
            "notify-pull-request",
            "notify-branch",
            "notify-runs",
        ] {
            let id = format!("proofread-setting/{id}");
            world.until(&format!("{words} finds {id}"), |it| it.shows(&id));
        }
        for _ in 0..2 {
            world.act(|window, cx| window.press("escape", cx));
        }
    }
}

#[gpui_kit::test]
fn the_switches_are_off_at_first_and_fit_the_smallest_window(cx: &mut TestAppContext) {
    let github = GitHub::serving([]);
    let mut world = World::new(cx, &github, "");
    let size = world.cx.update(|cx| proofread::min_window_size(cx));
    world.cx.simulate_window_resize(world.handle, size);
    for zooms in [0, 10] {
        for _ in 0..zooms {
            world.act(|window, cx| window.press("secondary-=", cx));
        }
        for (words, id, name) in [
            (
                "review requests",
                "notify-review-requests",
                "Someone asks for your review",
            ),
            (
                "new commits on a pull request",
                "notify-pull-request",
                "New commits on the pull request you are reviewing",
            ),
            (
                "new commits on a branch",
                "notify-branch",
                "New commits on the branch you are reviewing",
            ),
            (
                "finished plugin runs",
                "notify-runs",
                "A plugin run you started has finished",
            ),
        ] {
            world.open_page(words);
            world.act(|window, _| {
                let pages = window.find("proofread-settings-pages").bounds();
                let switch = window.find(format!("proofread-setting/{id}"));
                let at = switch.bounds();
                assert!(switch.visible(), "{id}");
                assert_eq!(support::name(&switch), Some(name));
                assert_eq!(switch.checked(), Some(false), "{id}");
                assert!(
                    at.left() >= pages.left() && at.right() <= pages.right(),
                    "{at:?} in {pages:?}"
                );
            });
            world.act(|window, cx| window.press("escape", cx));
        }
    }
}
