use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext, VisualTestContext, Window,
};
use proofread_extensions::ExtensionSources;
use proofread_github_standin::{
    Discussion, GitHub, Hidden, PrFile, PullRequest, ReplyBehavior, ReviewComment, SIGN_IN_CODE,
    SignInState, refused_address,
};

use crate::support;
use crate::support::plugins::{bundled_plugins, copy_directory};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const OTHER_URL: &str = "https://github.com/octo/proofread/pull/13";
const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
const TOKEN: &str = "ghp_exampleAccessToken0123456789";
const OLD_TOKEN: &str = "ghp_exampleOldToken9876543210";
const STATUS: &str = "proofread-account-status";
const PROBLEM: &str = "proofread-account-problem";
const FIELD: &str = "proofread-account-token";

fn pull_request(number: u64) -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number,
        title: "Add the pull request reader",
        body: None,
        base_ref: "main",
        base_sha: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
        head_ref: "pr-reader",
        head_sha: HEAD_SHA,
        merge_base_sha: "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7",
        files: vec![PrFile {
            path: "src/lib.rs",
            previous: None,
            status: "modified",
            old: Some("fn one() {}\n"),
            new: Some("fn one() {}\nfn two() {}\n"),
        }],
    }
}

fn thread() -> Discussion {
    Discussion {
        review_comments: vec![ReviewComment {
            id: 1001,
            in_reply_to: None,
            path: "src/lib.rs",
            line: Some(2),
            original_line: 2,
            side: "RIGHT",
            commit: HEAD_SHA,
            original_commit: HEAD_SHA,
            subject: "line",
            author: "grace",
            body: "Why two?",
            created_at: "2026-01-02T03:04:05Z",
        }],
        ..Discussion::default()
    }
}

fn github() -> GitHub {
    GitHub::serving([pull_request(12), pull_request(13)])
        .with_discussion("octo", "proofread", 12, thread())
        .with_account(TOKEN, "ada")
}

/// Keep it bound for the whole test: it owns the state directory.
struct Person {
    root: tempfile::TempDir,
    handle: AnyWindowHandle,
    view: Entity<proofread::Proofread>,
}

impl Person {
    /// With `kept` as the account's token before the window opens.
    fn at(cx: &mut TestAppContext, api: &str, kept: Option<&str>, signs_in: bool) -> Self {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().expect("temporary directory");
        let mut bundled = bundled_plugins();
        if signs_in {
            let own = root.path().join("bundled");
            copy_directory(&bundled, &own);
            let main = own.join("github/main.js");
            let source = std::fs::read_to_string(&main).expect("the plugin");
            let unset = "const SIGN_IN_CLIENT = \"\";";
            assert!(source.contains(unset), "the plugin names its client id");
            let named = source.replace(unset, "const SIGN_IN_CLIENT = \"Ov23liStandIn\";");
            std::fs::write(&main, named).expect("write the plugin");
            bundled = own;
        }
        let mut sources =
            ExtensionSources::at(root.path().join("plugins"), root.path().join("data"))
                .with_bundled_dir(bundled)
                .with_forge_api_base("github", api);
        if signs_in {
            sources = sources.with_forge_sign_in_origin("github", api);
        }
        cx.update(proofread::init);
        let store = proofread::StateStore::at(root.path().join("state/workspace.json"));
        let (handle, view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
        let person = Self { root, handle, view };
        if let Some(token) = kept {
            person.keep(cx, token);
        }
        person
    }

    fn new(cx: &mut TestAppContext, github: &GitHub, kept: Option<&str>) -> Self {
        Self::at(cx, &github.url(), kept, false)
    }

    fn signing_in(cx: &mut TestAppContext, github: &GitHub) -> Self {
        Self::at(cx, &github.url(), None, true)
    }

    fn keep(&self, cx: &mut TestAppContext, token: &str) {
        cx.update(|cx| {
            let host = self.view.read(cx).extensions().clone();
            host.update(cx, |host, _| {
                host.keep_forge_account_unchecked("github", token)
            })
        })
        .expect("keep the account");
    }

    fn frame<T>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Window) -> T) -> T {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            read(window)
        })
        .expect("render")
    }

    fn until(&self, cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&Window) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if self.frame(cx, &mut done) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.missing(cx, what);
    }

    /// The sign-in waits between its questions on the test's clock.
    fn until_polled(
        &self,
        cx: &mut TestAppContext,
        what: &str,
        mut done: impl FnMut(&Window) -> bool,
    ) {
        for _ in 0..600 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            if self.frame(cx, &mut done) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.missing(cx, what);
    }

    fn missing(&self, cx: &mut TestAppContext, what: &str) -> ! {
        let seen = self.frame(cx, |window| {
            window
                .elements()
                .into_iter()
                .filter(|element| element.visible())
                .filter_map(|element| support::name(&element).map(str::to_owned))
                .collect::<Vec<_>>()
        });
        panic!("{what} did not come; the window shows {seen:#?}");
    }

    /// Long enough for what is on its way to arrive.
    fn wait(&self, cx: &mut TestAppContext) {
        for _ in 0..30 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            self.frame(cx, |_| ());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.handle, |_, window, cx| window.press(key, cx))
            .expect("press");
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    /// What is on its way has not arrived after this: waiting for the test's
    /// own tasks would wait for the answer too.
    fn press_at_once(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.press(key, cx);
            window.render_frame(cx);
        })
        .expect("press");
    }

    fn write(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.handle, |_, window, cx| window.input(text, cx))
            .expect("type");
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    fn click(&self, cx: &mut TestAppContext, id: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find(id.to_owned()).visible(), "{id} is in view");
            window.click(id.to_owned(), cx);
        })
        .unwrap_or_else(|error| panic!("click {id}: {error}"));
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    fn scroll_to(&self, cx: &mut TestAppContext, id: &str) {
        for step in 0..60 {
            let is_seen = self.frame(cx, |window| {
                let pages = window.find("proofread-settings-pages").bounds();
                window.try_find(id.to_owned()).is_some_and(|target| {
                    target.visible() && pages.contains(&target.bounds().center())
                })
            });
            if is_seen {
                return;
            }
            cx.update_window(self.handle, |_, window, cx| {
                let by = gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(if step < 30 { 60. } else { -30. }),
                );
                window.scroll(
                    "proofread-settings-pages",
                    gpui_kit::ScrollDelta::Pixels(by),
                    cx,
                );
            })
            .expect("scroll");
        }
        panic!("{id} did not come into view");
    }

    fn open_pull_request(&self, cx: &mut TestAppContext, url: &str) {
        self.press(cx, "secondary-shift-p");
        self.write(cx, url);
        self.press(cx, "enter");
    }

    fn read_pull_request(&self, cx: &mut TestAppContext) {
        self.open_pull_request(cx, PR_URL);
        self.until(cx, "the review and its threads", |window| {
            shows(window, "proofread-review-title") && shows(window, "proofread-thread/github/1001")
        });
    }

    fn command(&self, cx: &mut TestAppContext, name: &str) {
        self.press(cx, "secondary-k");
        self.write(cx, name);
        self.press(cx, "enter");
    }

    /// Through the palette, for no task.
    fn account(&self, cx: &mut TestAppContext) {
        self.command(cx, "GitHub account");
        assert!(self.frame(cx, is_open), "the settings open");
    }

    fn connect_with(&self, cx: &mut TestAppContext, token: &str) {
        self.until(cx, "the token's field", |window| {
            window
                .try_find(FIELD)
                .is_some_and(|field| field.focused() == Some(true))
        });
        self.write(cx, token);
        self.press(cx, "enter");
    }

    fn says(&self, cx: &mut TestAppContext, id: &str) -> Option<String> {
        self.frame(cx, |window| label_of(window, id))
    }

    fn until_status(&self, cx: &mut TestAppContext, words: &str) {
        self.until(cx, words, |window| {
            label_of(window, STATUS).is_some_and(|status| status.contains(words))
        });
    }

    fn accounts(&self) -> PathBuf {
        self.root.path().join("data/accounts")
    }

    fn kept_token(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.accounts().join("github.token")).ok()?;
        [TOKEN, OLD_TOKEN]
            .into_iter()
            .find(|token| text.contains(token))
            .map(str::to_owned)
    }

    /// The files that hold `token`, by name.
    fn files_with(&self, token: &str) -> Vec<String> {
        fn walk(directory: &Path, token: &str, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, token, found);
                } else if std::fs::read(&path)
                    .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(token))
                {
                    found.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        let mut found = Vec::new();
        walk(self.root.path(), token, &mut found);
        found
    }
}

fn shows(window: &Window, id: &str) -> bool {
    window.try_find(id.to_owned()).is_some()
}

fn is_open(window: &Window) -> bool {
    shows(window, "proofread-settings-pages")
}

fn label_of(window: &Window, id: &str) -> Option<String> {
    window
        .try_find(id.to_owned())
        .and_then(|element| element.label().map(str::to_owned))
}

fn dialogs(window: &Window) -> usize {
    window.find_all_by_role(Role::Dialog).len()
}

fn says_anywhere(window: &Window, words: &str) -> bool {
    window.elements().iter().any(|element| {
        [element.label(), element.description(), element.value()]
            .into_iter()
            .flatten()
            .any(|text| text.contains(words))
    })
}

#[gpui_kit::test]
fn a_token_is_checked_before_it_is_kept_and_the_account_is_named(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, None);
    person.account(cx);
    person.frame(cx, |window| {
        assert!(!shows(window, "proofread-account-sign-in"));
        assert!(!shows(window, "proofread-account-reason"));
    });
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "ada. Connected");
    person.frame(cx, |window| {
        assert!(is_open(window), "no task asked for it, so the page stays");
        assert!(!says_anywhere(window, TOKEN));
        assert_eq!(dialogs(window), 1);
    });
    let asked: Vec<_> = github
        .received()
        .into_iter()
        .map(|request| (request.method, request.target, request.authorization))
        .collect();
    assert_eq!(
        asked,
        [(
            "GET".to_owned(),
            "/user".to_owned(),
            Some(format!("Bearer {TOKEN}"))
        )]
    );
    assert_eq!(person.kept_token().as_deref(), Some(TOKEN));
    assert_eq!(person.files_with(TOKEN), ["github.token"]);
}

#[gpui_kit::test]
fn a_refused_token_is_not_kept_and_the_one_before_it_stays(cx: &mut TestAppContext) {
    let github = github().with_account(OLD_TOKEN, "ada");
    let person = Person::new(cx, &github, None);
    person.account(cx);
    person.connect_with(cx, "ghp_mistyped");
    person.until(cx, "the refusal", |window| shows(window, PROBLEM));
    let problem = person.says(cx, PROBLEM).expect("the refusal");
    assert!(
        problem.contains("refused") && problem.contains("It was not saved."),
        "{problem}"
    );
    assert!(!problem.contains("ghp_mistyped"), "{problem}");
    person.frame(cx, |window| {
        let field = window.find(FIELD);
        assert_eq!(field.focused(), Some(true), "to be typed again");
    });
    assert!(person.files_with("ghp_mistyped").is_empty());

    person.keep(cx, OLD_TOKEN);
    person.press(cx, "escape");
    person.account(cx);
    person.click(cx, "proofread-account-replace");
    person.connect_with(cx, "ghp_mistyped");
    person.until(cx, "the refusal", |window| shows(window, PROBLEM));
    let problem = person.says(cx, PROBLEM).expect("the refusal");
    assert!(problem.contains("is as it was"), "{problem}");
    assert_eq!(person.kept_token().as_deref(), Some(OLD_TOKEN));
    person.click(cx, "proofread-account-cancel");
    person.frame(cx, |window| {
        assert!(shows(window, STATUS) && !shows(window, PROBLEM));
    });
}

#[gpui_kit::test]
fn a_token_that_could_not_be_checked_is_kept_as_not_checked(cx: &mut TestAppContext) {
    let api = format!("http://{}", refused_address());
    let person = Person::at(cx, &api, None, false);
    person.account(cx);
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "Token saved. Not checked yet");
    let status = person.says(cx, STATUS).expect("why");
    assert!(status.contains("The token is saved."), "{status}");
    assert!(
        person.frame(cx, |window| !shows(window, PROBLEM)),
        "it is said once, and it is no error"
    );
    assert_eq!(person.kept_token().as_deref(), Some(TOKEN));
    assert_eq!(person.files_with(TOKEN), ["github.token"]);
    assert!(person.frame(cx, is_open));
}

#[gpui_kit::test]
fn the_answer_for_an_earlier_token_changes_nothing(cx: &mut TestAppContext) {
    let github = github().with_account(OLD_TOKEN, "grace");
    github.delay_account(OLD_TOKEN, Duration::from_millis(600));
    let person = Person::new(cx, &github, None);
    person.account(cx);
    person.write(cx, OLD_TOKEN);
    person.press_at_once(cx, "enter");
    person.frame(cx, |window| {
        assert!(shows(window, "proofread-account-checking"));
        assert_eq!(
            window.find("proofread-account-connect").disabled(),
            Some(true)
        );
    });
    cx.update_window(person.handle, |_, window, cx| {
        window.click("proofread-account-cancel", cx)
    })
    .expect("cancel");
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "ada. Connected");
    person.wait(cx);
    person.until_status(cx, "ada. Connected");
    let asked: Vec<_> = github
        .authorizations()
        .into_iter()
        .map(|token| token.unwrap_or_default().contains(OLD_TOKEN))
        .collect();
    assert_eq!(asked, [true, false], "the earlier one was answered too");
    assert_eq!(person.kept_token().as_deref(), Some(TOKEN));
}

#[gpui_kit::test]
fn closing_ends_a_check_and_keeps_nothing_of_it(cx: &mut TestAppContext) {
    let github = github();
    github.delay_account(TOKEN, Duration::from_millis(300));
    let person = Person::new(cx, &github, None);
    person.account(cx);
    person.write(cx, TOKEN);
    person.press_at_once(cx, "enter");
    person.press_at_once(cx, "escape");
    assert!(!person.frame(cx, is_open));
    person.wait(cx);
    assert_eq!(person.kept_token(), None);
    assert!(!person.frame(cx, is_open), "nothing opens by itself");
    person.account(cx);
    person.frame(cx, |window| {
        assert!(!shows(window, STATUS));
        assert_eq!(window.find(FIELD).value().unwrap_or_default(), "");
    });
}

#[gpui_kit::test]
fn disconnecting_asks_in_the_row_and_changes_only_this_computer(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, Some(TOKEN));
    person.account(cx);
    person.click(cx, "proofread-account-check");
    person.until_status(cx, "ada. Connected");
    github.clear_received();

    person.click(cx, "proofread-account-disconnect");
    person.frame(cx, |window| {
        assert_eq!(dialogs(window), 1, "asked in the row");
        let question = label_of(window, "proofread-account-question").expect("the question");
        assert!(
            question.contains("Disconnect ada?") && question.contains("cannot be sent"),
            "{question}"
        );
        for (at, kind) in ["Fine-grained tokens", "Classic tokens"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                label_of(window, &format!("proofread-account-access-page/{at}")),
                Some(format!("{kind} on GitHub"))
            );
        }
        assert_eq!(
            window.find("proofread-account-cancel").focused(),
            Some(true),
            "the keyboard is on the way out"
        );
    });
    person.press(cx, "enter");
    assert_eq!(person.kept_token().as_deref(), Some(TOKEN));

    person.click(cx, "proofread-account-disconnect");
    person.click(cx, "proofread-account-disconnect-confirm");
    person.frame(cx, |window| {
        assert!(!shows(window, STATUS) && shows(window, FIELD));
    });
    assert!(
        !person.accounts().join("github.token").exists()
            && !person.accounts().join("github.json").exists()
    );
    assert!(github.received().is_empty(), "{:?}", github.received());
}

#[gpui_kit::test]
fn a_refusal_seen_while_reading_is_told_on_the_page(cx: &mut TestAppContext) {
    let github = github()
        .require_token(TOKEN, Hidden::AsUnauthorized)
        .with_account(OLD_TOKEN, "ada");
    let person = Person::new(cx, &github, Some(OLD_TOKEN));
    person.open_pull_request(cx, PR_URL);
    person.until(cx, "the refusal", |window| {
        shows(window, "proofread-forge-account-rejected")
    });
    github.clear_received();
    person.account(cx);
    person.until_status(cx, "Refused");
    let status = person.says(cx, STATUS).expect("the account");
    assert!(status.contains("HTTP 401"), "{status}");
    assert!(
        github.received().is_empty(),
        "opening the page asks nothing: {:?}",
        github.received()
    );

    // Connected from the palette: what failed is read, and the page stays.
    person.click(cx, "proofread-account-replace");
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "ada. Connected");
    assert!(person.frame(cx, is_open));
    person.until(cx, "the review behind the settings", |window| {
        shows(window, "proofread-review-title")
    });
}

#[gpui_kit::test]
fn connecting_for_no_task_does_not_open_the_pull_request_again(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, None);
    person.read_pull_request(cx);
    github.clear_received();
    person.account(cx);
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "ada. Connected");
    person.wait(cx);
    assert!(
        github
            .received()
            .iter()
            .all(|request| !request.target.ends_with("/pulls/12")),
        "{:?}",
        github.received()
    );
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn a_missing_permission_is_told_and_checked_again_without_another_token(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, Some(TOKEN));
    let sign_on = "Resource protected by organization SAML enforcement. You must grant your \
                   Personal Access token access to this organization.";
    for (message, told) in [
        (
            "Resource not accessible by personal access token",
            "missing a permission",
        ),
        (sign_on, sign_on),
    ] {
        github.fail_account(Some((403, message)));
        person.account(cx);
        person.click(cx, "proofread-account-check");
        person.until_status(cx, "Limited");
        let status = person.says(cx, STATUS).expect("the account");
        assert!(status.contains(told), "{status}");

        github.fail_account(None);
        person.click(cx, "proofread-account-check");
        person.until_status(cx, "ada. Connected");
        person.press(cx, "escape");
    }
    assert_eq!(person.kept_token().as_deref(), Some(TOKEN));
}

#[gpui_kit::test]
fn a_limit_met_while_reading_stands_until_that_is_read(cx: &mut TestAppContext) {
    let github = github();
    github.fail_discussions(Some(403));
    let person = Person::new(cx, &github, Some(TOKEN));
    person.open_pull_request(cx, PR_URL);
    person.until(cx, "the review", |window| {
        shows(window, "proofread-review-title")
    });
    person.account(cx);
    person.until_status(cx, "Refused for octo/proofread#12");
    person.click(cx, "proofread-account-check");
    person.until_status(cx, "ada. Limited");
    person.wait(cx);
    let status = person.says(cx, STATUS).expect("the account");
    assert!(status.contains("Limited"), "{status}");
    assert!(
        person.frame(cx, is_open),
        "it is not taken to be connected yet"
    );

    github.fail_discussions(None);
    person.click(cx, "proofread-account-check");
    person.until_status(cx, "ada. Connected");
    person.until(cx, "the threads", |window| {
        shows(window, "proofread-thread/github/1001")
    });
}

#[gpui_kit::test]
fn files_refused_for_want_of_access_are_read_with_the_next_account(cx: &mut TestAppContext) {
    // Of a pull request this large the files are read as they come into view.
    let large = PullRequest {
        files: (0..60)
            .map(|at| PrFile {
                path: format!("src/file{at:02}.rs").leak(),
                previous: None,
                status: "modified",
                old: Some("fn one() {}\n"),
                new: Some("fn two() {}\n"),
            })
            .collect(),
        ..pull_request(12)
    };
    let github = GitHub::serving([large])
        .with_account(OLD_TOKEN, "linus")
        .with_account(TOKEN, "ada");
    github.refuse_files(true);
    let person = Person::new(cx, &github, Some(OLD_TOKEN));
    person.open_pull_request(cx, PR_URL);
    let refused = "proofread-file-read-problem";
    person.until(cx, "the refusal", |window| shows(window, refused));
    github.refuse_files(false);
    person.account(cx);
    person.click(cx, "proofread-account-replace");
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "ada. Connected");
    person.until(cx, "the file", |window| !shows(window, refused));
    let read = github.received().into_iter().filter(|request| {
        request.target.contains("/contents/")
            && request
                .authorization
                .as_deref()
                .is_some_and(|sent| sent.contains(TOKEN))
    });
    assert!(read.count() > 0, "it is read without being scrolled to");
}

#[gpui_kit::test]
fn a_review_is_prepared_again_for_the_account_that_replaces_another(cx: &mut TestAppContext) {
    let github = github().with_account(OLD_TOKEN, "linus");
    let person = Person::new(cx, &github, Some(OLD_TOKEN));
    person.read_pull_request(cx);
    person.press(cx, "s");
    person.click(cx, "proofread-finish-verdict/approve");
    let send = "proofread-finish-send";
    person.until_polled(cx, "the review as linus", |window| {
        says_anywhere(window, "linus") && window.find(send).disabled() != Some(true)
    });

    person.account(cx);
    person.click(cx, "proofread-account-replace");
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "ada. Connected");
    person.press(cx, "escape");
    person.until_polled(cx, "the review as ada", |window| {
        let is_ready =
            shows(window, "proofread-finish-ready") && window.find(send).disabled() != Some(true);
        assert!(!is_ready || !says_anywhere(window, "linus"), "it is stale");
        is_ready && says_anywhere(window, "ada")
    });
    assert!(github.writes().is_empty(), "{:?}", github.writes());
}

#[gpui_kit::test]
fn a_review_refused_for_lack_of_access_leads_to_the_account(cx: &mut TestAppContext) {
    let github = github();
    github.reject_reviews_with(403, "Resource not accessible by personal access token");
    let person = Person::new(cx, &github, Some(TOKEN));
    person.read_pull_request(cx);
    person.press(cx, "s");
    person.click(cx, "proofread-finish-verdict/approve");
    person.until_polled(cx, "the prepared review", |window| {
        shows(window, "proofread-finish-ready")
    });
    person.click(cx, "proofread-finish-send");
    let again = "proofread-finish-account-again";
    person.until_polled(cx, "the refusal", |window| shows(window, again));
    person.click(cx, again);
    person.until_status(cx, "Refused for octo/proofread#12");
    let status = person.says(cx, STATUS).expect("the account");
    assert!(status.contains("Resource not accessible"), "{status}");
    assert_eq!(github.writes().len(), 1, "it is not sent by itself");
}

#[gpui_kit::test]
fn a_token_refused_when_a_thread_is_resolved_leads_to_the_account(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, Some(TOKEN));
    person.read_pull_request(cx);
    let resolve = "proofread-thread-resolve/github/1001";
    person.click(cx, "proofread-thread-heading/github/1001");
    person.until(cx, "the thread's state", |window| shows(window, resolve));
    github.fail_graphql(Some(401));
    person.click(cx, resolve);
    let connect = "proofread-thread-notice-connect/github/1001/0";
    person.until(cx, "why it was not resolved", |window| {
        shows(window, connect)
    });
    person.click(cx, connect);
    let reason = person.says(cx, "proofread-account-reason").expect("why");
    assert!(reason.contains("resolve threads in #12"), "{reason}");
    person.until_status(cx, "Refused");
    person.press(cx, "escape");

    github.clear_received();
    person.click(cx, resolve);
    assert!(
        person.frame(cx, is_open),
        "the token is known to be refused"
    );
    assert!(github.received().is_empty(), "{:?}", github.received());

    github.fail_graphql(None);
    person.click(cx, "proofread-account-replace");
    person.connect_with(cx, TOKEN);
    person.until(cx, "the review, with nothing more to say", |window| {
        !is_open(window) && !shows(window, connect)
    });
}

#[gpui_kit::test]
fn finishing_goes_on_where_it_was_and_sends_nothing(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, None);
    person.read_pull_request(cx);
    person.press(cx, "s");
    person.click(cx, "proofread-finish-verdict/approve");
    person.click(cx, "proofread-finish-connect");
    let reason = person.says(cx, "proofread-account-reason").expect("why");
    assert!(
        reason.contains("Connect to send your review of #12"),
        "{reason}"
    );
    person.connect_with(cx, TOKEN);
    person.until(cx, "Finish review", |window| {
        !is_open(window) && shows(window, "proofread-finish")
    });
    person.until_polled(cx, "the prepared review", |window| {
        shows(window, "proofread-finish-ready")
    });
    assert!(github.writes().is_empty(), "{:?}", github.writes());
}

#[gpui_kit::test]
fn a_refused_token_in_finish_review_leads_to_the_account_and_is_not_held_against_it(
    cx: &mut TestAppContext,
) {
    let github = github()
        .with_account(OLD_TOKEN, "ada")
        .require_token(OLD_TOKEN, Hidden::AsUnauthorized);
    let person = Person::new(cx, &github, Some(OLD_TOKEN));
    person.read_pull_request(cx);
    github.change_token(TOKEN);
    person.press(cx, "s");
    person.click(cx, "proofread-finish-verdict/approve");
    let again = "proofread-finish-account-again";
    person.until_polled(cx, "the refusal", |window| shows(window, again));
    person.frame(cx, |window| {
        assert!(!says_anywhere(
            window,
            &proofread_keys::written("Ctrl+Shift+P")
        ));
        assert!(shows(window, "proofread-finish-prepare"), "still offered");
    });
    person.click(cx, again);
    person.until_status(cx, "Refused");
    person.click(cx, "proofread-account-replace");
    person.connect_with(cx, TOKEN);
    person.until_polled(cx, "the prepared review", |window| {
        !is_open(window) && shows(window, "proofread-finish-ready") && !shows(window, again)
    });
    assert!(github.writes().is_empty(), "{:?}", github.writes());
}

#[gpui_kit::test]
fn a_reply_keeps_its_text_and_is_not_sent(cx: &mut TestAppContext) {
    let github = github();
    github.on_reply(ReplyBehavior::Accept);
    let person = Person::new(cx, &github, None);
    person.read_pull_request(cx);
    person.click(cx, "proofread-thread-reply/github/1001");
    person.write(cx, "One of them caches.");
    person.click(cx, "proofread-reply-connect");
    let reason = person.says(cx, "proofread-account-reason").expect("why");
    assert!(reason.contains("Connect to reply in #12"), "{reason}");
    person.connect_with(cx, TOKEN);
    person.until(cx, "the reply", |window| {
        !is_open(window) && shows(window, "proofread-reply-editor")
    });
    person.until(cx, "the keyboard in the reply", |window| {
        window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .any(|input| {
                input.label() == Some("Reply text")
                    && input.value() == Some("One of them caches.")
                    && input.focused() == Some(true)
            })
    });
    person.wait(cx);
    assert!(github.writes().is_empty(), "{:?}", github.writes());
}

#[gpui_kit::test]
fn acting_on_a_thread_without_an_account_says_what_it_is_for(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, Some(TOKEN));
    person.read_pull_request(cx);
    let resolve = "proofread-thread-resolve/github/1001";
    person.click(cx, "proofread-thread-heading/github/1001");
    person.until(cx, "the thread's state", |window| shows(window, resolve));
    cx.update(|cx| {
        let host = person.view.read(cx).extensions().clone();
        host.update(cx, |host, cx| {
            host.disconnect_forge_account("github").expect("disconnect");
            cx.notify();
        });
    });
    person.click(cx, resolve);
    let reason = person.says(cx, "proofread-account-reason").expect("why");
    assert!(reason.contains("resolve threads in #12"), "{reason}");
    person.connect_with(cx, TOKEN);
    person.until(cx, "the review", |window| !is_open(window));
    person.wait(cx);
    assert!(github.writes().is_empty(), "{:?}", github.writes());
}

#[gpui_kit::test]
fn threads_an_account_was_refused_for_are_read_once_it_is_connected(cx: &mut TestAppContext) {
    let github = github();
    github.fail_discussions(Some(401));
    let person = Person::new(cx, &github, Some(OLD_TOKEN));
    person.open_pull_request(cx, PR_URL);
    person.until(cx, "the review", |window| {
        shows(window, "proofread-review-title")
    });
    cx.update_window(person.handle, |_, window, cx| {
        support::show_threads(window, cx)
    })
    .expect("the Threads tab");
    person.until(cx, "that the threads could not be read", |window| {
        shows(window, "proofread-discussion-connect")
    });
    person.click(cx, "proofread-discussion-connect");
    let reason = person.says(cx, "proofread-account-reason").expect("why");
    assert!(
        reason.contains("Connect to read the threads of #12"),
        "{reason}"
    );
    github.fail_discussions(None);
    person.click(cx, "proofread-account-replace");
    person.connect_with(cx, TOKEN);
    person.until(cx, "the threads", |window| {
        !is_open(window)
            && !shows(window, "proofread-discussion-failed")
            && shows(window, "proofread-thread/github/1001")
    });
}

#[gpui_kit::test]
fn a_task_left_behind_is_not_gone_back_to(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, None);
    person.read_pull_request(cx);
    person.press(cx, "s");
    person.click(cx, "proofread-finish-connect");
    person.press(cx, "escape");
    person.open_pull_request(cx, OTHER_URL);
    person.until(cx, "the other review", |window| {
        shows(window, "proofread-review-title") && !shows(window, "proofread-finish")
    });
    person.account(cx);
    person.frame(cx, |window| {
        assert!(!shows(window, "proofread-account-reason"));
    });
    person.connect_with(cx, TOKEN);
    person.until_status(cx, "ada. Connected");
    person.press(cx, "escape");
    person.wait(cx);
    person.frame(cx, |window| {
        assert!(!is_open(window) && !shows(window, "proofread-finish"));
    });
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn signing_in_from_the_palette_shows_whose_account_it_is(cx: &mut TestAppContext) {
    let github = github().signing_in(TOKEN);
    let person = Person::signing_in(cx, &github);
    person.account(cx);
    person.frame(cx, |window| {
        let sign_in = window.find("proofread-account-sign-in");
        assert_eq!(sign_in.focused(), Some(true), "signing in leads");
        assert!(!shows(window, FIELD) && shows(window, "proofread-account-paste"));
    });
    person.press(cx, "enter");
    person.until_polled(cx, "the code", |window| {
        label_of(window, "proofread-account-code")
            .is_some_and(|code| code == format!("Code {SIGN_IN_CODE}"))
    });
    person.until(cx, "the keyboard at the next step", |window| {
        window.find("proofread-account-open").focused() == Some(true)
    });
    github.set_sign_in(SignInState::Approved);
    person.until_polled(cx, "the account", |window| {
        label_of(window, STATUS).is_some_and(|status| status.contains("ada. Connected"))
    });
    assert!(person.frame(cx, is_open));
    assert_eq!(person.files_with(TOKEN), ["github.token"]);
}

#[gpui_kit::test]
fn a_sign_in_that_failed_is_told_beside_the_account_there_is(cx: &mut TestAppContext) {
    for (state, words) in [
        (SignInState::Denied, "cancelled"),
        (SignInState::Expired, "expired"),
    ] {
        let mut cx = cx.new_app();
        let cx = &mut cx;
        let github = github().signing_in(TOKEN);
        let person = Person::signing_in(cx, &github);
        person.keep(cx, OLD_TOKEN);
        person.account(cx);
        person.click(cx, "proofread-account-replace");
        person.click(cx, "proofread-account-sign-in");
        person.until_polled(cx, "the code", |window| {
            shows(window, "proofread-account-code")
        });
        github.set_sign_in(state);
        person.until_polled(cx, "what went wrong", |window| {
            label_of(window, PROBLEM)
                .is_some_and(|problem| problem.contains(words) && problem.contains("is as it was"))
        });
        assert!(person.frame(cx, |window| shows(window, STATUS)));
        assert_eq!(person.kept_token().as_deref(), Some(OLD_TOKEN));

        person.click(cx, "proofread-account-replace");
        person.click(cx, "proofread-account-cancel");
        assert!(
            person.frame(cx, |window| !shows(window, PROBLEM)),
            "it is not about what is done next"
        );
    }
}

#[gpui_kit::test]
fn a_sign_in_ends_with_the_plugin_it_is_for(cx: &mut TestAppContext) {
    let github = github().signing_in(TOKEN);
    let person = Person::signing_in(cx, &github);
    person.account(cx);
    person.click(cx, "proofread-account-sign-in");
    person.until_polled(cx, "the code", |window| {
        shows(window, "proofread-account-code")
    });
    github.set_sign_in(SignInState::Approved);
    let host = cx.update(|cx| person.view.read(cx).extensions().clone());
    host.update(cx, |host, cx| {
        host.unload("dev.proofread.github", cx);
        assert!(host.forge_sign_in("github").is_none());
    });
    github.clear_received();
    person.wait(cx);
    assert!(github.received().is_empty(), "{:?}", github.received());
    assert!(person.files_with(TOKEN).is_empty());
}

#[gpui_kit::test]
fn turning_a_forge_off_names_the_sign_in_it_ends(cx: &mut TestAppContext) {
    let github = github().signing_in(TOKEN);
    let person = Person::signing_in(cx, &github);
    person.account(cx);
    person.click(cx, "proofread-account-sign-in");
    person.until_polled(cx, "the code", |window| {
        shows(window, "proofread-account-code")
    });
    cx.update_window(person.handle, |_, window, cx| {
        window.render_frame(cx);
        // From the list of pages: the palette would close the settings, and
        // end the sign-in with them.
        let named = support::find_all_by_name(window, "GitHub");
        let left = |it: &gpui_kit::test::ElementSnapshot| it.bounds().left();
        let listed = named
            .iter()
            .filter(|it| it.visible())
            .min_by(|a, b| left(a).partial_cmp(&left(b)).expect("a place"))
            .expect("the plugin's page");
        let center = listed.bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        window.render_frame(cx);
        window.click("proofread-plugin-switch-page/dev.proofread.github", cx);
    })
    .expect("turn it off");
    cx.run_until_parked();
    let asked = person.frame(cx, |window| {
        let question = window.find("proofread-plugin-question");
        question.label().unwrap_or_default().to_owned()
    });
    assert_eq!(
        asked,
        "Turn off GitHub?\nThe account you are connecting is not connected."
    );
}

#[gpui_kit::test]
fn every_way_out_ends_a_sign_in_and_drops_its_token(cx: &mut TestAppContext) {
    for way in ["cancel", "escape", "close", "palette"] {
        let mut cx = cx.new_app();
        let cx = &mut cx;
        let github = github().signing_in(TOKEN);
        let person = Person::signing_in(cx, &github);
        person.read_pull_request(cx);
        person.account(cx);
        person.click(cx, "proofread-account-sign-in");
        person.until_polled(cx, "the code", |window| {
            shows(window, "proofread-account-code")
        });
        github.set_sign_in(SignInState::Approved);
        match way {
            "cancel" => person.click(cx, "proofread-account-cancel"),
            "escape" => person.press(cx, "escape"),
            "close" => {
                cx.update_window(person.handle, |_, window, cx| {
                    let close = window
                        .within("dialog")
                        .find_all_by_label("Close")
                        .into_iter()
                        .next()
                        .expect("the settings' close button")
                        .bounds()
                        .center();
                    window.pointer_down(close, gpui_kit::MouseButton::Left, cx);
                    window.pointer_up(close, gpui_kit::MouseButton::Left, cx);
                })
                .expect("close");
            }
            _ => person.press(cx, "secondary-k"),
        }
        cx.run_until_parked();
        person.until(cx, "what was asked before", |window| {
            way == "cancel" || !is_open(window)
        });
        github.clear_received();
        person.wait(cx);
        let polled = github
            .received()
            .iter()
            .any(|request| request.target.starts_with("/login/"));
        assert!(!polled, "{way}: GitHub is asked no more");
        assert_eq!(person.kept_token(), None, "{way}");
        assert!(person.files_with(TOKEN).is_empty(), "{way}");
        person.frame(cx, |window| {
            assert_eq!(is_open(window), way == "cancel", "{way}");
        });
    }
}

#[gpui_kit::test]
fn closing_the_window_ends_a_sign_in(cx: &mut TestAppContext) {
    let github = github().signing_in(TOKEN);
    let person = Person::signing_in(cx, &github);
    person.account(cx);
    person.click(cx, "proofread-account-sign-in");
    person.until_polled(cx, "the code", |window| {
        shows(window, "proofread-account-code")
    });
    github.set_sign_in(SignInState::Approved);
    let mut window = VisualTestContext::from_window(person.handle, cx);
    assert!(window.simulate_close());
    for _ in 0..10 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(person.kept_token(), None);
}

#[gpui_kit::test]
fn tokens_no_provider_uses_are_listed_and_can_be_removed(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, None);
    // Kept for another address, and by a plugin that is not loaded.
    let text = {
        person.keep(cx, OLD_TOKEN);
        let file = person.accounts().join("github.token");
        std::fs::read_to_string(file).expect("the token's file")
    };
    let elsewhere = text.replace(&github.url(), "https://git.example.com");
    assert_ne!(elsewhere, text);
    std::fs::write(person.accounts().join("github.token"), &elsewhere).expect("another address");
    std::fs::write(person.accounts().join("gitlab.token"), &elsewhere).expect("another plugin");

    person.account(cx);
    for (provider, reason) in [
        ("gitlab", "not loaded"),
        ("github", "https://git.example.com"),
    ] {
        person.frame(cx, |window| {
            let row = window.find(format!("proofread-setting-field/account-unused/{provider}"));
            let about = row.description().unwrap_or_default().to_owned();
            assert!(about.contains(reason), "{about}");
        });
        let file = person.accounts().join(format!("{provider}.token"));
        person.click(cx, &format!("proofread-account-unused-remove/{provider}"));
        person.frame(cx, |window| {
            let row = window.find(format!("proofread-setting-field/account-unused/{provider}"));
            let about = row.description().unwrap_or_default();
            assert_eq!(
                about,
                "Remove the token for https://git.example.com? It is deleted from this computer."
            );
            let title = if provider == "github" {
                "GitHub"
            } else {
                provider
            };
            assert_eq!(row.label(), Some(title));
        });
        person.click(cx, "proofread-account-unused-cancel");
        assert!(file.exists());
        person.click(cx, &format!("proofread-account-unused-remove/{provider}"));
        person.click(cx, "proofread-account-unused-confirm");
        assert!(!file.exists());
        person.frame(cx, |window| {
            assert!(!shows(
                window,
                &format!("proofread-setting-field/account-unused/{provider}")
            ));
        });
    }
}

#[gpui_kit::test]
fn removing_a_token_not_in_use_leaves_a_sign_in_alone(cx: &mut TestAppContext) {
    let github = github().signing_in(TOKEN);
    let person = Person::signing_in(cx, &github);
    person.keep(cx, OLD_TOKEN);
    let file = person.accounts().join("github.token");
    std::fs::rename(&file, person.accounts().join("gitlab.token")).expect("another plugin's");
    person.account(cx);
    person.click(cx, "proofread-account-sign-in");
    person.until_polled(cx, "the code", |window| {
        shows(window, "proofread-account-code")
    });
    person.scroll_to(cx, "proofread-account-unused-remove/gitlab");
    person.click(cx, "proofread-account-unused-remove/gitlab");
    person.click(cx, "proofread-account-unused-confirm");
    assert!(!person.accounts().join("gitlab.token").exists());
    assert!(person.frame(cx, |window| shows(window, "proofread-account-code")));
    github.set_sign_in(SignInState::Approved);
    person.until_polled(cx, "the account", |window| {
        label_of(window, STATUS).is_some_and(|status| status.contains("ada. Connected"))
    });
}

#[gpui_kit::test]
fn the_search_and_the_palette_find_accounts_by_either_name(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, None);
    let row = "proofread-setting-field/account/github";
    for name in ["GitHub account", "Access token"] {
        person.command(cx, name);
        person.until(cx, name, |window| {
            window.try_find(row).is_some_and(|row| row.visible())
        });
        person.press(cx, "escape");

        person.press(cx, "secondary-,");
        assert!(person.frame(cx, |window| !shows(window, row)));
        person.write(cx, name);
        person.until(cx, name, |window| {
            window.try_find(row).is_some_and(|row| row.visible())
        });
        person.press(cx, "escape");
    }
}

#[gpui_kit::test]
fn the_field_is_in_view_under_the_reason_for_it(cx: &mut TestAppContext) {
    let github = github();
    let person = Person::new(cx, &github, None);
    person.read_pull_request(cx);
    person.press(cx, "s");
    person.click(cx, "proofread-finish-connect");
    cx.simulate_window_resize(
        person.handle,
        gpui_kit::size(gpui_kit::px(640.), gpui_kit::px(480.)),
    );
    for _ in 0..10 {
        person.press(cx, "secondary-=");
    }
    person.frame(cx, |window| {
        let pages = window.find("proofread-settings-pages").bounds();
        let field = window.find(FIELD);
        assert!(shows(window, "proofread-account-reason"));
        assert_eq!(field.focused(), Some(true));
        assert!(
            field.visible() && field.bounds().bottom() < pages.bottom(),
            "{:?} in {pages:?}",
            field.bounds()
        );
    });
}

#[gpui_kit::test]
fn the_account_fits_small_windows_and_the_largest_interface(cx: &mut TestAppContext) {
    for (zoomed, kept) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut cx = cx.new_app();
        let cx = &mut cx;
        let github = github();
        let person = Person::new(cx, &github, kept.then_some(TOKEN));
        cx.simulate_window_resize(
            person.handle,
            gpui_kit::size(gpui_kit::px(640.), gpui_kit::px(480.)),
        );
        if zoomed {
            for _ in 0..10 {
                person.press(cx, "secondary-=");
            }
        }
        person.account(cx);
        if !kept {
            person.frame(cx, |window| {
                let field = window.find(FIELD);
                assert_eq!(field.focused(), Some(true));
                assert!(field.visible(), "zoomed {zoomed}: what has the keyboard");
            });
            continue;
        }
        person.scroll_to(cx, "proofread-account-disconnect");
        person.click(cx, "proofread-account-disconnect");
        person.scroll_to(cx, "proofread-account-cancel");
        person.frame(cx, |window| {
            let pages = window.find("proofread-settings-pages").bounds();
            let row = window
                .find("proofread-setting-field/account/github")
                .bounds();
            assert!(
                row.left() > pages.left() && row.right() < pages.right(),
                "zoomed {zoomed}: {row:?} in {pages:?}"
            );
            let cancel = window.find("proofread-account-cancel");
            assert!(cancel.visible(), "zoomed {zoomed}");
            assert!(cancel.bounds().right() < row.right(), "zoomed {zoomed}");
        });
    }
}
