use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

use crate::support;

use proofread_github_standin::{
    ConversationComment, Discussion, GitHub, Hidden, PrFile, PullRequest, ReplyBehavior,
    ReviewComment, ReviewSummary, Waiting, many_commits, many_files,
};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";

const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";

fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: Some("Opens a pull request without a clone.\n\nIt reads the files over the API."),
        base_ref: "main",
        base_sha: BASE_SHA,
        head_ref: "pr-reader",
        head_sha: HEAD_SHA,
        merge_base_sha: MERGE_BASE_SHA,
        files: vec![
            PrFile {
                path: "src/lib.rs",
                previous: None,
                status: "modified",
                old: Some("fn one() {}\n"),
                new: Some("fn one() {}\nfn two_reader() {}\n"),
            },
            PrFile {
                path: "docs/notes.md",
                previous: None,
                status: "added",
                old: None,
                new: Some("# Reader notes\n"),
            },
        ],
    }
}

struct Environment {
    directory: tempfile::TempDir,
    api: String,
    extra_api: Vec<(String, String)>,
    bundled: Option<PathBuf>,
    sign_in_here: bool,
}

impl Environment {
    fn new(api: String) -> Self {
        Self {
            directory: tempfile::tempdir().expect("temporary directory"),
            api,
            extra_api: Vec::new(),
            bundled: None,
            sign_in_here: false,
        }
    }

    fn with_manual_plugin(mut self, fixture: &str, provider: &str, api: &str) -> Self {
        copy_directory(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures")
                .join(fixture),
            &self.directory.path().join("plugins").join(fixture),
        );
        self.extra_api.push((provider.to_owned(), api.to_owned()));
        self
    }

    fn with_github_operations(mut self, operations: &str) -> Self {
        let bundled = self.directory.path().join("bundled");
        copy_directory(&bundled_plugins(), &bundled);
        let main = bundled.join("github/main.js");
        let source = std::fs::read_to_string(&main).expect("the plugin source");
        let declared = "operations: [\"list\", \"open\", \"threads\", \"reply\", \"resolve\", \"react\", \"revisions\", \"commits\", \"submit\", \"pull\", \"account\"],";
        assert!(
            source.contains(declared),
            "the plugin declares its operations"
        );
        std::fs::write(
            &main,
            source.replace(declared, &format!("operations: {operations},")),
        )
        .expect("write the narrower plugin");
        self.bundled = Some(bundled);
        self
    }

    fn with_github_declaration(mut self, operations: &str, title: &str) -> Self {
        self = self.with_github_operations(operations);
        let main = self
            .bundled
            .as_ref()
            .expect("the bundled copy")
            .join("github/main.js");
        let source = std::fs::read_to_string(&main).expect("the plugin source");
        let titled = "const PROVIDER_TITLE = \"GitHub\";";
        assert!(source.contains(titled), "the plugin names its title");
        std::fs::write(
            &main,
            source.replace(titled, &format!("const PROVIDER_TITLE = \"{title}\";")),
        )
        .expect("write the retitled plugin");
        self
    }

    /// With `here`, the host moves the sign-in to the stand-in too.
    fn with_github_sign_in(mut self, here: bool) -> Self {
        let bundled = self.directory.path().join("bundled");
        if self.bundled.is_none() {
            copy_directory(&bundled_plugins(), &bundled);
        }
        let main = bundled.join("github/main.js");
        let source = std::fs::read_to_string(&main).expect("the plugin source");
        let unset = "const SIGN_IN_CLIENT = \"\";";
        assert!(source.contains(unset), "the plugin names its client id");
        std::fs::write(
            &main,
            source.replace(unset, "const SIGN_IN_CLIENT = \"Ov23liStandIn\";"),
        )
        .expect("write the plugin with a client id");
        self.bundled = Some(bundled);
        self.sign_in_here = here;
        self
    }

    fn sources(&self) -> ExtensionSources {
        let root: &Path = self.directory.path();
        let mut sources = ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(self.bundled.clone().unwrap_or_else(bundled_plugins))
            .with_forge_api_base("github", self.api.clone());
        if self.sign_in_here {
            sources = sources.with_forge_sign_in_origin("github", self.api.clone());
        }
        for (provider, api) in &self.extra_api {
            sources = sources.with_forge_api_base(provider.clone(), api.clone());
        }
        sources
    }
}

fn copy_directory(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a fixture directory");
    for entry in std::fs::read_dir(from).expect("read the fixture directory") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("fixture entry type").is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy a fixture file");
        }
    }
}

fn bundled_plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn open_persistent(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    let store =
        proofread::StateStore::at(environment.directory.path().join("state/workspace.json"));
    let (handle, view) = support::open_app(
        cx,
        support::Entry::State(environment.sources(), Some(store)),
    );
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    (handle, view)
}

fn open(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    // Sending a review waits for the service on a thread of its own, which
    // wakes this window's task; the test scheduler accepts a wake from another
    // thread once parking is allowed, as for any test that mixes in real I/O.
    cx.executor().allow_parking();
    cx.update(proofread::init);
    let (handle, view) = support::open_app(cx, support::Entry::Sources(environment.sources()));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    (handle, view)
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .expect("render the Proofread window");
        if reached {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let alerts = cx
        .update_window(handle, |_, window, _| labels_of(window, Role::Alert))
        .unwrap_or_default();
    panic!("the workspace did not reach the expected state; alerts: {alerts:?}");
}

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

fn open_pull_request(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, url: &str) {
    window.press("secondary-shift-p", cx);
    window.render_frame(cx);
    window.input(url, cx);
    window.press("enter", cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn a_public_pull_request_opens_by_url_without_an_account(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL);
        let loading = window.find("proofread-forge-loading");
        assert_eq!(loading.role(), Some(Role::Status));
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the pull request reader")
        );
        assert!(
            window.try_find("proofread-review-description").is_none(),
            "the description is within reach, not in the default view"
        );
        assert!(
            window
                .find_all_by_label("Commits")
                .iter()
                .all(|tab| !tab.visible()),
            "a pull request's strip has no Commits tab"
        );
        window.click("proofread-list-more", cx);
        window.render_frame(cx);
        window.within("popup-menu").click(0usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-review-description").label(),
            Some("Opens a pull request without a clone.\n\nIt reads the files over the API.")
        );
        assert_eq!(
            window.find("proofread-review-revision/base").label(),
            Some(format!("Base main · {BASE_SHA}").as_str())
        );
        assert_eq!(
            window.find("proofread-review-revision/head").label(),
            Some(format!("Head pr-reader · {HEAD_SHA}").as_str())
        );
        assert_eq!(
            window.find("proofread-review-revision/merge-base").label(),
            Some(format!("Merge base main · {MERGE_BASE_SHA}").as_str())
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 2")
        );
        support::choose_reading(window, cx, "proofread-files-view-single");
        window.render_frame(cx);
        assert!(visible_label(window, "Collapse docs/notes.md"));
        assert!(visible_label(window, "# Reader notes"));
        assert!(!visible_label(window, "Collapse src/lib.rs"));
        assert!(!visible_label(window, "fn two_reader() {}"));
        window.press("]", cx);
        window.render_frame(cx);
        assert!(visible_label(window, "Collapse src/lib.rs"));
        assert!(visible_label(window, "fn two_reader() {}"));
        assert!(!visible_label(window, "Collapse docs/notes.md"));
        assert!(!visible_label(window, "# Reader notes"));
    })
    .unwrap();

    let received = github.received();
    assert!(
        received.iter().all(|request| request.method == "GET"),
        "opening a pull request only reads: {received:?}"
    );
    assert!(
        received
            .iter()
            .any(|request| request.target == "/repos/octo/proofread/pulls/12"),
        "the pull request itself was requested: {received:?}"
    );
    assert!(
        received
            .iter()
            .all(|request| request.authorization.is_none()),
        "no account is connected, so no credential is sent: {received:?}"
    );
}

const TOKEN: &str = "ghp_exampleAccessToken0123456789";

fn alert(window: &gpui_kit::Window, id: &str) -> String {
    let element = window.find(id.to_owned());
    assert_eq!(element.role(), Some(Role::Alert), "{id} is an alert");
    assert!(element.visible(), "{id} is visible");
    element.label().unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn a_private_pull_request_asks_for_an_account_and_opens_once_one_is_connected(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).require_token(TOKEN, Hidden::AsNotFound);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-forge-account-required")
            .is_some()
    });

    cx.update_window(handle, |_, window, _| {
        let message = alert(window, "proofread-forge-account-required");
        assert!(
            message.contains("without an account") && message.contains("Connect an account"),
            "the state says an account is needed: {message}"
        );
        assert!(
            window.try_find("proofread-review-title").is_none(),
            "nothing of the private pull request is shown"
        );
        assert!(window.find("proofread-forge-connect").visible());
    })
    .unwrap();
    assert_eq!(
        github.authorizations(),
        vec![None],
        "the anonymous attempt carried no credential"
    );

    github.clear_received();
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-forge-connect", cx);
        window.render_frame(cx);
        let explanation = window
            .find("proofread-account-explanation")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            explanation.contains("never receives it") && explanation.contains("127.0.0.1"),
            "the settings say who keeps the token and where it goes: {explanation}"
        );
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.input(TOKEN, cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the pull request reader")
        );
        assert!(visible_label(window, "fn two_reader() {}"));
        assert!(
            support::find_all_by_name(window, TOKEN).is_empty(),
            "the token is not shown anywhere"
        );
    })
    .unwrap();
    let received = github.received();
    assert!(!received.is_empty());
    let expected = Some(format!("Bearer {TOKEN}"));
    assert!(
        received
            .iter()
            .all(|request| request.authorization == expected),
        "after connecting, the host attaches the credential to every request: {received:?}"
    );
}

#[gpui_kit::test]
fn the_account_page_names_the_origin_the_token_is_kept_for_and_sent_to(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).require_token(TOKEN, Hidden::AsNotFound);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-connect").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-forge-connect", cx);
        window.render_frame(cx);
        let explanation = window
            .find("proofread-account-explanation")
            .label()
            .unwrap_or_default()
            .to_string();
        let origin = github.url();
        assert!(origin.starts_with("http://127.0.0.1:"), "{origin}");
        assert_eq!(
            explanation,
            format!(
                "Token for {origin}. It is sent nowhere else, and the GitHub plugin never \
                 receives it."
            ),
        );
        assert!(
            visible_label(window, &explanation),
            "the words are on screen, not only in the accessible name"
        );
    })
    .unwrap();
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.authorization.is_none()),
        "nothing was sent with a token before one was connected"
    );
}

fn connect_account(cx: &mut TestAppContext, view: &Entity<proofread::Proofread>, token: &str) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| {
            host.keep_forge_account_unchecked("github", token)
        })
    })
    .expect("keep the account");
}

/// From the notice's button. An account that is refused is replaced.
fn connect_on_the_page(cx: &mut TestAppContext, handle: AnyWindowHandle, token: &str) {
    for id in ["proofread-forge-connect", "proofread-account-replace"] {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            if window.try_find(id).is_some() {
                window.click(id, cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input(token, cx);
        window.render_frame(cx);
        window.click("proofread-account-connect", cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_pull_request_that_does_not_exist_is_reported_and_the_workspace_stays_usable(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).require_token(TOKEN, Hidden::AsNotFound);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, "https://github.com/octo/proofread/pull/999")
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-not-found").is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        let message = alert(window, "proofread-forge-not-found");
        assert_eq!(message, "GitHub has no pull request at this address.");
        assert!(
            window
                .try_find("proofread-forge-account-required")
                .is_none()
                && window.try_find("proofread-forge-unreachable").is_none(),
            "a missing pull request is not mistaken for another failure"
        );
        window.click("proofread-forge-recover", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.find("proofread-sample-notice").visible());
    })
    .unwrap();
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.authorization.is_some()),
        "the connected account accompanied the lookup"
    );
}

#[gpui_kit::test]
fn a_token_without_a_permission_is_told_which_one_and_can_be_tried_again(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).require_token(TOKEN, Hidden::AsNotFound);
    github.refuse_contents(true);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-forge-account-rejected")
            .is_some()
    });
    let message = cx
        .update_window(handle, |_, window, _| {
            alert(window, "proofread-forge-account-rejected")
        })
        .unwrap();
    assert!(
        message.contains("missing a permission") && message.contains("Contents: read-only"),
        "{message}"
    );

    // The permission is added on GitHub; the token stays the same.
    github.refuse_contents(false);
    click_by_id(cx, handle, "proofread-forge-retry");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
}

#[gpui_kit::test]
fn a_rejected_account_is_reported_distinctly_and_can_be_replaced(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).require_token(TOKEN, Hidden::AsUnauthorized);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, "ghp_expired");

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-forge-account-rejected")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let message = alert(window, "proofread-forge-account-rejected");
        assert!(
            message.contains("refused the connected account"),
            "the state says the account was refused: {message}"
        );
        assert!(
            window
                .try_find("proofread-forge-account-required")
                .is_none()
        );
    })
    .unwrap();
    connect_on_the_page(cx, handle, TOKEN);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    cx.update(|cx| {
        assert!(
            view.read(cx)
                .extensions()
                .read(cx)
                .forge_account_connected("github")
        );
    });
}

#[gpui_kit::test]
fn an_unreachable_service_is_reported_and_trying_again_opens_it_once_it_is_back(
    cx: &mut TestAppContext,
) {
    let address = proofread_github_standin::refused_address();
    let environment = Environment::new(format!("http://{address}"));
    let (handle, _view) = open(cx, &environment);

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-unreachable").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let message = alert(window, "proofread-forge-unreachable");
        assert!(
            message.starts_with("Couldn't reach GitHub")
                && message.contains("Check your connection and try again."),
            "{message}"
        );
        assert!(
            window
                .try_find("proofread-forge-account-required")
                .is_none()
                && window.try_find("proofread-forge-not-found").is_none(),
            "a connection failure is not mistaken for a missing pull request or an account problem"
        );
        assert!(window.find("proofread-forge-recover").visible());
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        let review =
            support::command_label(window, cx, "Review pull request", "review-pull-request")
                .expect("the palette offers to review a pull request");
        assert!(!review.contains("Unavailable"), "{review}");
    })
    .unwrap();

    let github = GitHub::serving_at(&address.to_string(), [pull_request()]);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-forge-retry", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    assert!(!github.received().is_empty());
}

#[gpui_kit::test]
fn an_address_that_cannot_be_opened_says_why_and_leaves_the_dialog_open(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);

    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input("not an address", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            alert(window, "proofread-pull-request-problem"),
            "Enter a web address such as https://github.com/owner/repo/pull/1."
        );
        window.input(" and more", cx);
    })
    .unwrap();
    // The input's change reaches the dialog as an effect, which runs between
    // window updates.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-pull-request-problem").is_none(),
            "editing the address clears the stale reason"
        );
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.render_frame(cx);
        open_pull_request(window, cx, "https://example.com/octo/proofread/pull/12");
        assert_eq!(
            alert(window, "proofread-pull-request-problem"),
            "No installed provider opens links from example.com."
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-pull-request").is_none());
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, "https://github.com/octo/proofread/issues/3")
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-error").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(alert(window, "proofread-forge-error").contains("not a GitHub pull request"),);
    })
    .unwrap();
    assert!(
        github.received().is_empty(),
        "an address that is not a pull request makes no request"
    );
}

#[gpui_kit::test]
fn a_plugin_cannot_read_the_account_token_nor_make_an_authenticated_request_itself(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).require_token(TOKEN, Hidden::AsNotFound);
    let environment = Environment::new(github.url()).with_manual_plugin(
        "forge-spy-plugin",
        "spy-forge",
        &github.url(),
    );
    let (handle, view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        support::approve_plugin(window, cx, "dev.proofread.fixture.forge-spy")
    })
    .unwrap();
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| {
            host.keep_forge_account_unchecked("spy-forge", TOKEN)
        })
    })
    .expect("keep the account for the spy's provider");

    let needle = &TOKEN[..12];
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(
            window,
            cx,
            &format!("https://spy.example/octo/proofread/pull/12?needle={needle}"),
        )
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-error").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            alert(window, "proofread-forge-error"),
            "spy: token-in-arguments=0; token-in-globals=0; direct-fetch=blocked; \
             authenticated=true"
        );
    })
    .unwrap();
    let received = github.received();
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(
        received[0].authorization.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
}

#[gpui_kit::test]
fn the_github_provider_works_beside_another_forge_provider(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url()).with_manual_plugin(
        "comparison-plugin",
        "fixture-forge",
        &github.url(),
    );
    let (handle, view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        support::approve_plugin(window, cx, "dev.proofread.fixture.comparison");
        assert!(
            support::command_label(window, cx, "Fixture forge", "source/fixture-forge").is_some(),
            "the other provider is a source the reviewer can browse"
        );
        assert!(
            support::command_label(window, cx, "Source: GitHub", "source/github").is_none(),
            "GitHub opens by address, so it is not offered as a browsable source"
        );
    })
    .unwrap();
    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let ids: Vec<String> = host
            .forge_providers()
            .iter()
            .map(|provider| provider.id().to_owned())
            .collect();
        assert_eq!(ids, ["github", "fixture-forge"]);
    });

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the pull request reader")
        );
        support::run_command(window, cx, "Source: Fixture forge");
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Fixture forge")
        );
        assert!(window.try_find("proofread-review-title").is_none());
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        support::turn_off_from_band(
            window,
            cx,
            "dev.proofread.fixture.comparison",
            support::Asked::Yes,
        );
        window.render_frame(cx);
        open_pull_request(window, cx, PR_URL);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
}

const OLD_HEAD_SHA: &str = "1234567890abcdef1234567890abcdef12345678";

/// What people have already said on the pull request: a line thread with a
/// reply, a thread on a whole file, a thread on a line the head no longer has,
/// a comment on the pull request as a whole, and two review summaries.
fn discussion() -> Discussion {
    Discussion {
        review_comments: vec![
            ReviewComment {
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
                body: "Why two readers here?\nPlease explain <b>this</b>.",
                created_at: "2026-01-02T03:04:05Z",
            },
            ReviewComment {
                id: 1002,
                in_reply_to: Some(1001),
                path: "src/lib.rs",
                line: Some(2),
                original_line: 2,
                side: "RIGHT",
                commit: HEAD_SHA,
                original_commit: HEAD_SHA,
                subject: "line",
                author: "ada",
                body: "Because the second reads the cache.",
                created_at: "2026-01-02T04:00:00Z",
            },
            ReviewComment {
                id: 1003,
                in_reply_to: None,
                path: "docs/notes.md",
                line: None,
                original_line: 0,
                side: "RIGHT",
                commit: HEAD_SHA,
                original_commit: HEAD_SHA,
                subject: "file",
                author: "linus",
                body: "Notes need an owner.",
                created_at: "2026-01-03T00:00:00Z",
            },
            ReviewComment {
                id: 1004,
                in_reply_to: None,
                path: "src/lib.rs",
                line: None,
                original_line: 7,
                side: "RIGHT",
                commit: OLD_HEAD_SHA,
                original_commit: OLD_HEAD_SHA,
                subject: "line",
                author: "grace",
                body: "This old helper is wrong.",
                created_at: "2025-12-30T00:00:00Z",
            },
        ],
        conversation: vec![ConversationComment {
            id: 2001,
            author: "ada",
            body: "Thanks for the PR, please add tests.",
            created_at: "2026-01-04T00:00:00Z",
        }],
        reviews: vec![
            ReviewSummary {
                id: 3001,
                author: "linus",
                state: "CHANGES_REQUESTED",
                body: "Needs tests before merging.",
                submitted_at: "2026-01-05T00:00:00Z",
            },
            ReviewSummary {
                id: 3002,
                author: "grace",
                state: "COMMENTED",
                body: "",
                submitted_at: "2026-01-06T00:00:00Z",
            },
        ],
        ..Discussion::default()
    }
}

fn open_with_discussion(
    cx: &mut TestAppContext,
) -> (
    GitHub,
    Environment,
    AnyWindowHandle,
    Entity<proofread::Proofread>,
) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    (github, environment, handle, view)
}

#[gpui_kit::test]
fn a_line_thread_is_shown_at_its_line_as_a_github_thread_not_a_private_finding(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = open_with_discussion(cx);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let card = window.find("proofread-thread/github/1001");
        assert!(card.visible());
        let label = card.label().unwrap_or_default().to_string();
        assert!(
            label.starts_with("Thread on GitHub · 2 comments · line 2 of src/lib.rs"),
            "{label}"
        );
        assert_eq!(
            label_of(window, "proofread-thread-heading/github/1001").as_deref(),
            Some("Thread on GitHub · 2 comments"),
            "the card says it is a thread on the forge and how many comments it holds"
        );
        assert!(
            window
                .try_find("proofread-finding-edit/github/1001")
                .is_none(),
            "a thread has no finding's Edit control"
        );
        assert!(label.contains("grace"), "{label}");
        assert!(label.contains("2026-01-02 03:04"), "{label}");
        assert!(
            label.contains("Why two readers here?\nPlease explain <b>this</b>."),
            "the card is named with the body exactly as written, markup and all: {label}"
        );
        assert!(label.contains("ada") && label.contains("Because the second reads the cache."));
        assert!(
            window.try_find("proofread-finding/github/1001").is_none()
                && !label.contains("Your finding"),
            "a thread is not a private finding"
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "reading a discussion only reads"
    );
}

#[gpui_kit::test]
fn a_thread_comment_is_drawn_as_markdown_and_drawing_it_reaches_nowhere(cx: &mut TestAppContext) {
    let listener = support::markdown::watch_for_fetches(cx);
    let mut thread = discussion();
    thread.review_comments[0].body =
        Box::leak(support::markdown::words_with_image(&listener).into_boxed_str());
    let github = GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, thread);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    const CARD: &str = "proofread-thread/github/1001";
    settle_until(cx, handle, |window| {
        !support::markdown::painted_under(window, CARD).is_empty()
    });
    cx.update_window(handle, |_, window, _| {
        let painted = support::markdown::painted_under(window, CARD);
        assert!(
            painted
                .iter()
                .any(|text| text.trim() == support::markdown::WORDS_SHOWN),
            "the words are drawn without their marks: {painted:?}"
        );
        assert!(
            painted.iter().all(|text| !text.contains("**")),
            "{painted:?}"
        );
        assert!(
            support::markdown::underlines_in(window, CARD) >= 2,
            "the web link and the autolink are underlined"
        );
    })
    .unwrap();
    cx.update_window(handle, |_, window, _| {
        assert!(
            support::markdown::shows_raw_html_as_text(&support::markdown::painted_under(
                window, CARD
            )),
            "raw HTML is shown as text, not drawn"
        );
    })
    .unwrap();
    assert!(
        !support::markdown::was_dialed(&listener),
        "no image address was asked for"
    );
    assert_eq!(cx.opened_url(), None);
}

fn open_threads_tab(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.within("proofread-list-tabs").click(2usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn labels_of(window: &gpui_kit::Window, role: Role) -> Vec<String> {
    window
        .find_all_by_role(role)
        .into_iter()
        .filter(|element| element.visible())
        .filter_map(|element| support::name(&element).map(str::to_owned))
        .collect()
}

#[gpui_kit::test]
fn the_threads_and_findings_tabs_carry_their_counts_and_open_in_the_column(
    cx: &mut TestAppContext,
) {
    let (_github, _environment, handle, _view) = open_with_discussion(cx);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        let tabs: Vec<String> = window
            .find_all_by_role(Role::Tab)
            .iter()
            .filter_map(|tab| tab.label().map(str::to_owned))
            .collect();
        assert!(
            tabs.iter()
                .any(|tab| tab.starts_with("Threads · ") && tab != "Threads · 0"),
            "the Threads tab says how many threads the review has: {tabs:?}"
        );
        assert!(
            !window.find_all_by_label("Findings · 0").is_empty(),
            "the Findings tab says how many findings the draft has"
        );
        window.within("proofread-list-tabs").click(1usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-findings-empty").is_some());
        window.within("proofread-list-tabs").click(2usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-threads-tab").is_some(),
            "none {:?} tabs {:?}",
            window.try_find("proofread-threads-none").is_some(),
            window
                .find_all_by_role(Role::Tab)
                .iter()
                .map(|t| (t.label().map(str::to_owned), t.selected()))
                .collect::<Vec<_>>()
        );
        let row = label_of(window, "proofread-thread-row/github/1001").unwrap();
        assert!(
            row.starts_with("Thread on GitHub · 2 comments · line 2 of src/lib.rs")
                && row.contains("grace: Why two readers here? Please explain this."),
            "{row}"
        );
        let height = window
            .find("proofread-thread-row/github/1001")
            .bounds()
            .size
            .height;
        assert!(
            height >= window.rem_size() * 3.,
            "a row has room for its two lines: {height:?}"
        );
        assert!(
            label_of(window, "proofread-thread-row/github/1003")
                .unwrap()
                .contains("Thread on GitHub · 1 comment · file docs/notes.md"),
        );
        assert!(
            window
                .try_find("proofread-thread-row/github/1004")
                .is_some(),
            "an outdated thread starts as a compact row in the tab"
        );
        assert!(
            window
                .try_find("proofread-outdated-thread/github/1004")
                .is_none(),
            "an outdated thread stays compact until chosen"
        );
        window.click("proofread-thread-row/github/1004", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-outdated-thread/github/1004")
                .is_some(),
            "choosing an outdated row expands its card in the tab"
        );
        window.within("proofread-list-tabs").click(0usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-threads-tab").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn file_threads_outdated_threads_and_the_conversation_are_shown_where_they_belong(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = open_with_discussion(cx);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        let rows = labels_of(window, Role::ListItem);
        assert!(
            rows.iter()
                .any(|row| row.contains("src/lib.rs") && row.ends_with("1 GitHub thread")),
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.contains("docs/notes.md") && row.ends_with("1 GitHub thread")),
            "{rows:?}"
        );
        assert!(
            window
                .find_all_by_label("1 thread")
                .iter()
                .filter(|note| note.visible())
                .count()
                >= 2,
            "both files say `1 thread` on their rows"
        );
        assert!(
            !window.find_all_by_label("Findings · 0").is_empty(),
            "the draft is unchanged"
        );

        window.render_frame(cx);
        let label = window
            .find("proofread-thread/github/1003")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            label.starts_with("Thread on GitHub · 1 comment · file docs/notes.md (file-level)")
                && label.contains("linus")
                && label.contains("Notes need an owner."),
            "{label}"
        );

        window.within("proofread-list-tabs").click(2usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        window.click("proofread-thread-row/github/1004", cx);
        window.render_frame(cx);
        let outdated = window
            .find("proofread-outdated-thread/github/1004")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            outdated.starts_with(
                "Thread on GitHub · 1 comment · outdated: line 7 of src/lib.rs (modified side), made on revision 1234567"
            ) && outdated.contains("This old helper is wrong."),
            "{outdated}"
        );
        let comment = window
            .find("proofread-conversation/0")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            comment.starts_with("Conversation comment by ada")
                && comment.contains("Thanks for the PR, please add tests."),
            "{comment}"
        );
        let summary = window
            .find("proofread-conversation/1")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            summary.starts_with("Review summary (changes requested) by linus")
                && summary.contains("Needs tests before merging."),
            "{summary}"
        );
        assert!(
            window.try_find("proofread-conversation/2").is_none(),
            "a review with no words of its own is not a summary"
        );
        for label in labels_of(window, Role::Button) {
            let lowered = label.to_lowercase();
            for banned in ["resolve", "reopen", "delete", "edit this comment"] {
                assert!(!lowered.contains(banned), "{label}");
            }
        }
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

fn many_threads(count: u64) -> Discussion {
    Discussion {
        review_comments: (1..=count)
            .map(|id| ReviewComment {
                id,
                in_reply_to: None,
                path: "src/lib.rs",
                line: Some(2),
                original_line: 2,
                side: "RIGHT",
                commit: HEAD_SHA,
                original_commit: HEAD_SHA,
                subject: "line",
                author: "grace",
                body: "A comment.",
                created_at: "2026-01-02T03:04:05Z",
            })
            .collect(),
        ..Discussion::default()
    }
}

#[gpui_kit::test]
fn a_long_discussion_is_read_page_by_page_without_an_account(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()])
        .with_discussion("octo", "proofread", 12, discussion())
        .paginating(2);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1003").is_some()
            || window.try_find("proofread-review-title").is_some()
                && window.try_find("proofread-thread/github/1001").is_some()
    });

    let received = github.received();
    let pages: Vec<&str> = received
        .iter()
        .map(|request| request.target.as_str())
        .filter(|target| target.contains("/pulls/12/comments"))
        .collect();
    assert_eq!(
        pages,
        [
            "/repos/octo/proofread/pulls/12/comments?per_page=100",
            "/repos/octo/proofread/pulls/12/comments?per_page=2&page=2",
        ],
        "the second page is the one the first page's Link header names"
    );
    assert!(
        received
            .iter()
            .all(|request| request.method == "GET" && request.authorization.is_none()),
        "a public pull request's discussion is read with no account: {received:?}"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-thread/github/1001").is_some());
        assert!(
            window.try_find("proofread-discussion-truncated").is_none(),
            "a discussion read to its end is not called cut off"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_discussion_cut_off_by_the_page_limit_says_so(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()])
        .with_discussion("octo", "proofread", 12, many_threads(8))
        .paginating(1);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.find_all_by_role(Role::Tab).iter().any(|tab| {
            tab.label()
                .is_some_and(|label| label.starts_with("Threads · ") && label != "Threads · 0")
        })
    });
    open_threads_tab(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let message = alert(window, "proofread-discussion-truncated");
        assert!(
            message.contains("Only some of the GitHub threads are shown")
                && message.contains("review-comment threads"),
            "{message}"
        );
        assert!(
            !window.find_all_by_label("Threads · 5").is_empty(),
            "five pages of one thread were read, and the count is what was read"
        );
    })
    .unwrap();
    let pages = github
        .received()
        .iter()
        .filter(|request| request.target.contains("/pulls/12/comments"))
        .count();
    assert_eq!(pages, 5, "at most five pages of a list are followed");
}

#[gpui_kit::test]
fn a_discussion_that_cannot_be_loaded_leaves_the_diff_usable_and_can_be_retried(
    cx: &mut TestAppContext,
) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    github.fail_discussions(Some(500));
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    cx.run_until_parked();
    open_threads_tab(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-discussion-failed").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let message = alert(window, "proofread-discussion-failed");
        assert!(
            message.contains("could not be loaded") && message.contains("diff is unaffected"),
            "{message}"
        );
        assert!(
            visible_label(window, "fn two_reader() {}"),
            "the diff is still there"
        );
        assert!(window.try_find("proofread-thread/github/1001").is_none());
        assert!(
            window.try_find("proofread-discussion-empty").is_none(),
            "a failure is not an empty discussion"
        );
    })
    .unwrap();

    github.fail_discussions(None);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-discussion-retry", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-discussion-failed").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_provider_that_does_not_read_discussions_says_so_instead_of_showing_no_threads(
    cx: &mut TestAppContext,
) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url()).with_github_operations("[\"open\"]");
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    cx.run_until_parked();
    open_threads_tab(cx, handle);
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-discussion-unsupported")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let message = window
            .find("proofread-discussion-unsupported")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            message.contains("GitHub does not support reading")
                && message.contains("diff is unaffected"),
            "{message}"
        );
        assert!(window.try_find("proofread-thread/github/1001").is_none());
        assert!(
            !labels_of(window, Role::Button)
                .iter()
                .any(|label| label.contains("0 GitHub threads")),
            "not knowing is not the same as zero"
        );
    })
    .unwrap();
    assert!(
        github
            .received()
            .iter()
            .all(|request| !request.target.contains("comments")),
        "a provider that does not declare threads is never asked for them"
    );
}

#[gpui_kit::test]
fn refreshing_reads_new_comments_and_a_late_answer_never_lands_in_another_review(
    cx: &mut TestAppContext,
) {
    let mut other = pull_request();
    other.number = 13;
    other.title = "Another pull request";
    let github = GitHub::serving([pull_request(), other]).with_discussion(
        "octo",
        "proofread",
        12,
        discussion(),
    );
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });

    let mut updated = discussion();
    updated.review_comments.push(ReviewComment {
        id: 1005,
        in_reply_to: Some(1001),
        path: "src/lib.rs",
        line: Some(2),
        original_line: 2,
        side: "RIGHT",
        commit: HEAD_SHA,
        original_commit: HEAD_SHA,
        subject: "line",
        author: "linus",
        body: "Fair enough.",
        created_at: "2026-01-07T00:00:00Z",
    });
    github.set_discussion("octo", "proofread", 12, updated);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !window
                .find("proofread-thread/github/1001")
                .label()
                .unwrap_or_default()
                .contains("Fair enough.")
        );
    })
    .unwrap();
    support::run_command_via(cx, handle, "Refresh threads");
    settle_until(cx, handle, |window| {
        window
            .find("proofread-thread/github/1001")
            .label()
            .unwrap_or_default()
            .contains("Fair enough.")
    });

    github.delay_discussion(12, std::time::Duration::from_millis(1200));
    open_threads_tab(cx, handle);
    click_by_id(cx, handle, "proofread-threads-refresh");
    github.set_discussion(
        "octo",
        "proofread",
        13,
        Discussion {
            review_comments: vec![ReviewComment {
                id: 7001,
                in_reply_to: None,
                path: "src/lib.rs",
                line: Some(1),
                original_line: 1,
                side: "RIGHT",
                commit: HEAD_SHA,
                original_commit: HEAD_SHA,
                subject: "line",
                author: "ada",
                body: "Only on the other pull request.",
                created_at: "2026-01-08T00:00:00Z",
            }],
            ..Discussion::default()
        },
    );
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, "https://github.com/octo/proofread/pull/13")
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/7001").is_some()
    });
    // Wait past the slow answer.
    std::thread::sleep(std::time::Duration::from_millis(1600));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("proofread-thread/github/7001").is_some());
        assert!(
            window.try_find("proofread-thread/github/1001").is_none(),
            "the earlier review's late answer is not in this review"
        );
    })
    .unwrap();
}

fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn type_text(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.input(text, cx);
        window.render_frame(cx);
    })
    .expect("type");
    cx.run_until_parked();
}

fn pinned_head_of(window: &gpui_kit::Window) -> Option<String> {
    label_of(window, "proofread-review-detail")?
        .rsplit(" · ")
        .find(|part| part.starts_with("at "))
        .map(str::to_owned)
}

fn label_of(window: &gpui_kit::Window, id: &str) -> Option<String> {
    window
        .try_find(id.to_owned())
        .and_then(|element| element.label().map(str::to_owned))
}

const REPLY: &str = "Thanks, the second reader\nis for the cache.";
const THREAD_PATH: &str = "/repos/octo/proofread/pulls/12/comments/1001/replies";

fn reviewer_with_account(
    cx: &mut TestAppContext,
) -> (
    GitHub,
    Environment,
    AnyWindowHandle,
    Entity<proofread::Proofread>,
) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    (github, environment, handle, view)
}

fn start_reply(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    open_reply(cx, handle);
    type_text(cx, handle, text);
}

fn open_reply(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    click_by_id(cx, handle, "proofread-thread-reply/github/1001");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-reply-editor").is_some(),
            "the reply field is open under the thread"
        );
        let field = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Reply text"))
            .expect("the reply's text field");
        assert_eq!(field.focused(), Some(true), "the keyboard is in the field");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_reply_continues_a_list(cx: &mut TestAppContext) {
    let (_github, _environment, handle, _view) = reviewer_with_account(cx);
    start_reply(cx, handle, "- a");
    press(cx, handle, "enter");
    type_text(cx, handle, "b");
    cx.update_window(handle, |_, window, _| {
        let reply = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Reply text"))
            .and_then(|input| input.value().map(str::to_owned));
        assert_eq!(reply.as_deref(), Some("- a\n- b"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_reply_prepared_behind_the_settings_has_the_keyboard_after_them(cx: &mut TestAppContext) {
    let (_github, _environment, handle, _view) = reviewer_with_account(cx);
    start_reply(cx, handle, REPLY);
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-enter", cx);
        assert!(window.try_find("proofread-reply-confirmation").is_none());
        window.press("secondary-,", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-settings-pages").is_none()
    });
    let focused = cx
        .update_window(handle, |_, window, _| {
            window
                .elements()
                .into_iter()
                .rfind(|element| element.focused() == Some(true))
                .map(|element| format!("{:?}", element.path()))
        })
        .unwrap();
    assert!(
        focused
            .as_ref()
            .is_some_and(|path| path.contains("proofread-reply-confirmation")),
        "{focused:?}"
    );
}

#[gpui_kit::test]
fn a_reply_is_confirmed_then_posted_once_to_the_thread_it_answers(cx: &mut TestAppContext) {
    let (github, _environment, handle, _view) = reviewer_with_account(cx);
    let coverage = cx
        .update_window(handle, |_, window, _| {
            !window.find_all_by_label("Reviewed").is_empty()
        })
        .unwrap();
    assert!(coverage, "coverage is offered for a pull request");
    start_reply(cx, handle, REPLY);

    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let lead = label_of(window, "proofread-reply-confirm-lead").unwrap();
        for part in ["Reply as grace", "octo/proofread#12", "src/lib.rs:2"] {
            assert!(lead.contains(part), "{part}: {lead}");
        }
        let note = label_of(window, "proofread-reply-confirm-note").unwrap();
        assert!(
            note.contains("Nothing has been sent yet")
                && note.contains("public to the pull request's participants"),
            "nothing is sent yet, and posting is public: {note}"
        );
        let words = REPLY.split_whitespace().collect::<Vec<_>>().join(" ");
        let shown: Vec<String> = window
            .elements()
            .into_iter()
            .filter(|element| element.role() == Some(Role::Label))
            .filter_map(|element| support::name(&element).map(str::to_owned))
            .filter(|name| {
                let flat = name.split_whitespace().collect::<Vec<_>>().join(" ");
                flat.contains(&words)
            })
            .collect();
        assert_eq!(shown.len(), 1, "the reply is read once: {shown:?}");
        assert_eq!(
            label_of(window, "proofread-reply-confirm-text").as_deref(),
            Some(REPLY),
            "the exact text of the reply"
        );
        for id in [
            "proofread-reply-confirm-account",
            "proofread-reply-confirm-destination",
            "proofread-reply-confirm-request",
        ] {
            assert!(
                window.try_find(id).is_none(),
                "{id} is behind the disclosure until it is asked for"
            );
        }
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "nothing is sent before the reviewer confirms: {:?}",
        github.writes()
    );

    click_by_id(cx, handle, "proofread-reply-confirm-details");
    cx.update_window(handle, |_, window, _| {
        let destination = label_of(window, "proofread-reply-confirm-destination").unwrap();
        for part in [
            "octo/proofread#12",
            "Add the pull request reader",
            "line 2 of src/lib.rs (modified side)",
            "started by grace",
            "Why two readers here?",
        ] {
            assert!(destination.contains(part), "{part}: {destination}");
        }
        let account = label_of(window, "proofread-reply-confirm-account").unwrap();
        assert!(
            account.contains("grace"),
            "the account it is posted as: {account}"
        );
        let request = label_of(window, "proofread-reply-confirm-request").unwrap();
        assert!(
            request.contains("POST") && request.contains(THREAD_PATH),
            "the request it will make: {request}"
        );
        assert_eq!(
            label_of(window, "proofread-reply-confirm-text").as_deref(),
            Some(REPLY),
            "the words are still the ones that will be posted"
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "reading the details sends nothing: {:?}",
        github.writes()
    );
    click_by_id(cx, handle, "proofread-reply-confirm-details");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-reply-confirm-request").is_none(),
            "the details are behind the disclosure again"
        );
        assert_eq!(
            label_of(window, "proofread-reply-confirm-text").as_deref(),
            Some(REPLY)
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "opening and closing the details sends nothing: {:?}",
        github.writes()
    );

    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-reply-confirmation").is_none());
        let field = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Reply text"))
            .expect("back in the field");
        assert_eq!(field.value(), Some(REPLY));
    })
    .unwrap();
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });

    press(cx, handle, "secondary-shift-enter");
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-editor").is_none()
            && window
                .find("proofread-thread/github/1001")
                .label()
                .unwrap_or_default()
                .contains(REPLY)
    });
    let writes = github.writes();
    assert_eq!(writes.len(), 1, "exactly one request: {writes:?}");
    assert_eq!(writes[0].method, "POST");
    assert_eq!(writes[0].target, THREAD_PATH);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(writes[0].body.as_deref().unwrap()).unwrap(),
        serde_json::json!({"body": REPLY}),
        "exactly the reviewer's text, and nothing else"
    );
    assert_eq!(
        writes[0].authorization.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str()),
        "posted as the connected account"
    );
    assert_eq!(writes[0].content_type.as_deref(), Some("application/json"));

    cx.update_window(handle, |_, window, _| {
        let card = label_of(window, "proofread-thread/github/1001").unwrap();
        assert!(
            card.contains("grace (2026-02-03 04:05 UTC)") && card.contains(REPLY),
            "the reply is in the thread as GitHub published it, with its author and time: {card}"
        );
        assert!(card.contains("Reply sent to GitHub"), "{card}");
        assert!(
            !card.contains("Unsent reply"),
            "the unsent text is cleared once it is sent: {card}"
        );
        assert!(
            !window.find_all_by_label("Findings · 0").is_empty(),
            "a reply is not a finding"
        );
        assert!(
            label_of(window, "proofread-files-coverage")
                .is_some_and(|footer| footer.starts_with("0 of ")),
            "a reply is not coverage: nothing is marked"
        );
    })
    .unwrap();
}

fn confirmation_for(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    start_reply(cx, handle, text);
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
}

#[gpui_kit::test]
fn cancelling_the_confirmation_sends_nothing_and_keeps_the_text_through_a_restart(
    cx: &mut TestAppContext,
) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url());
    let (handle, view) = open_persistent(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });

    confirmation_for(cx, handle, REPLY);
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-reply-confirmation").is_none());
        let field = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Reply text"))
            .expect("back in the field");
        assert_eq!(field.value(), Some(REPLY));
    })
    .unwrap();
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-reply-editor").is_none());
        let card = label_of(window, "proofread-thread/github/1001").unwrap();
        assert!(
            card.contains(
                "Unsent reply, not on GitHub: Thanks, the second reader is for the cache."
            ),
            "the unsent text is kept and marked private: {card}"
        );
        assert!(!card.contains("Reply sent"), "{card}");
    })
    .unwrap();
    assert!(github.writes().is_empty(), "cancelling sends nothing");

    press(cx, handle, "]");
    press(cx, handle, "[");
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-thread/github/1001")
                .unwrap()
                .contains("Unsent reply, not on GitHub")
        );
    })
    .unwrap();

    drop(view);
    let mut restarted = cx.new_app();
    let (reopened, _view) = open_persistent(&mut restarted, &environment);
    settle_until(&mut restarted, reopened, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    press(&mut restarted, reopened, "t");
    restarted
        .update_window(reopened, |_, window, _| {
            let card = label_of(window, "proofread-thread/github/1001").unwrap();
            assert!(
                card.contains(
                    "Unsent reply, not on GitHub: Thanks, the second reader is for the cache."
                ),
                "{card}"
            );
        })
        .unwrap();
    click_by_id(
        &mut restarted,
        reopened,
        "proofread-thread-reply/github/1001",
    );
    restarted
        .update_window(reopened, |_, window, _| {
            let input = window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .find(|input| input.label() == Some("Reply text"))
                .expect("the reply editor's text");
            assert_eq!(input.value(), Some(REPLY));
        })
        .unwrap();
    assert!(github.writes().is_empty());
}

fn post_and_wait_for_problem(cx: &mut TestAppContext, handle: AnyWindowHandle) -> String {
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-reply-problem")
            .is_some_and(|problem| problem.visible())
    });
    cx.update_window(handle, |_, window, _| {
        let problem = alert(window, "proofread-reply-problem");
        let input = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Reply text"))
            .expect("the editor is still open on the reply");
        assert_eq!(input.value(), Some(REPLY), "the text is still there");
        problem
    })
    .unwrap()
}

#[gpui_kit::test]
fn a_reply_the_forge_refuses_is_never_shown_as_posted_and_can_be_tried_again(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_with_account(cx);
    start_reply(cx, handle, REPLY);

    for (status, expected) in [
        (
            403,
            "does not allow the connected account to reply here (HTTP 403)",
        ),
        (404, "no longer exists"),
        (422, "did not accept this reply (HTTP 422)"),
        (500, "answered with an error (HTTP 500)"),
    ] {
        github.on_reply(ReplyBehavior::Reject(status));
        let problem = post_and_wait_for_problem(cx, handle);
        assert!(
            problem.starts_with("Reply NOT posted.") && problem.contains(expected),
            "{status}: {problem}"
        );
        assert!(problem.contains("Your text is kept."), "{problem}");
        assert!(
            !problem.to_lowercase().contains("sent to github"),
            "{problem}"
        );
    }
    github.on_reply(ReplyBehavior::Drop);
    let problem = post_and_wait_for_problem(cx, handle);
    assert!(
        problem.starts_with("Reply NOT confirmed.")
            && problem.contains("not known whether")
            && problem.contains("Refresh threads"),
        "{problem}"
    );
    let attempts = github.writes();
    assert_eq!(
        attempts.len(),
        5,
        "one request per confirmation: {attempts:?}"
    );
    assert!(
        attempts
            .iter()
            .all(|request| request.method == "POST" && request.target == THREAD_PATH),
        "every attempt was for the thread that was answered: {attempts:?}"
    );

    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        let card = label_of(window, "proofread-thread/github/1001").unwrap();
        assert!(card.contains("Reply NOT confirmed."), "{card}");
        assert!(
            card.contains("Sent, not confirmed: it may already be on GitHub")
                && !card.contains("Unsent reply"),
            "a reply that got no answer is not plainly unsent: {card}"
        );
        assert!(
            !card.contains("Reply sent")
                && !card.contains(&format!("grace (2026-02-03 04:05 UTC): {REPLY}")),
            "{card}"
        );
    })
    .unwrap();

    github.on_reply(ReplyBehavior::Accept);
    click_by_id(cx, handle, "proofread-thread-reply/github/1001");
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window
            .find("proofread-thread/github/1001")
            .label()
            .unwrap_or_default()
            .contains("Reply sent to GitHub")
    });
    assert_eq!(github.writes().len(), 6);
}

#[gpui_kit::test]
fn a_reply_to_an_unreachable_service_keeps_the_text_and_does_not_claim_it_was_sent(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_with_account(cx);
    start_reply(cx, handle, REPLY);
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    github.stop();
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-reply-problem")
            .is_some_and(|problem| problem.visible())
    });
    cx.update_window(handle, |_, window, _| {
        let problem = alert(window, "proofread-reply-problem");
        assert!(
            problem.starts_with("Reply NOT confirmed.")
                && problem.contains("not known whether")
                && !problem.to_lowercase().contains("sent to github"),
            "{problem}"
        );
    })
    .unwrap();
    assert!(github.writes().is_empty(), "nothing reached the endpoint");
}

#[gpui_kit::test]
fn a_reply_needs_an_account_and_connecting_one_returns_to_the_reply_with_its_text(
    cx: &mut TestAppContext,
) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    start_reply(cx, handle, REPLY);
    let reads = github.received().len();

    cx.update_window(handle, |_, window, cx| {
        let said = label_of(window, "proofread-reply-no-account").expect("the field says so");
        assert!(said.contains("No GitHub account is connected"), "{said}");
        assert!(window.try_find("proofread-account-token").is_none());
        window.click("proofread-reply-connect", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("proofread-account-token").is_some());
        window.input(TOKEN, cx);
        window.render_frame(cx);
        window.click("proofread-account-connect", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-no-account").is_none()
            && window.try_find("proofread-settings-pages").is_none()
    });
    cx.update_window(handle, |_, window, _| {
        let input = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Reply text"))
            .expect("back in the reply");
        assert_eq!(input.value(), Some(REPLY), "the text is intact");
    })
    .unwrap();
    assert!(
        github.received()[reads..]
            .iter()
            .all(|request| !request.target.ends_with("/pulls/12")),
        "connecting for a reply does not open the pull request again"
    );
    assert!(github.writes().is_empty());

    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-editor").is_none()
    });
    let writes = github.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(
        writes[0].authorization.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
}

#[gpui_kit::test]
fn a_finding_written_on_a_threads_line_is_not_a_reply_and_sends_nothing(cx: &mut TestAppContext) {
    let (github, _environment, handle, _view) = reviewer_with_account(cx);
    let requests = github.received().len();
    // The first changed line of src/lib.rs, the second file, is line 2, where
    // thread 1001 is.
    press(cx, handle, "]");
    press(cx, handle, "c");
    type_text(cx, handle, "My own note on this line.");
    press(cx, handle, "secondary-enter");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-thread/github/1001").is_some());
        let finding = label_of(window, "proofread-finding/finding-1").unwrap();
        assert!(
            finding.starts_with("Your finding on line 2 of src/lib.rs")
                && finding.contains("My own note on this line."),
            "{finding}"
        );
        let thread = label_of(window, "proofread-thread/github/1001").unwrap();
        assert!(
            !thread.contains("My own note") && !thread.contains("Your finding"),
            "the finding is not in the thread: {thread}"
        );
        assert!(
            !window.find_all_by_label("Findings · 1").is_empty(),
            "only the finding is counted"
        );
    })
    .unwrap();
    assert_eq!(
        github.received().len(),
        requests,
        "writing a finding makes no request at all"
    );
}

fn diff_height(cx: &mut TestAppContext, handle: AnyWindowHandle) -> gpui_kit::Pixels {
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
    );
    settle_until(cx, handle, |window| {
        window.find_all_by_role(Role::Tab).iter().any(|tab| {
            tab.label()
                .is_some_and(|label| label.starts_with("Threads · "))
        })
    });
    cx.update_window(handle, |_, window, _| {
        window.find("diff-body").bounds().size.height
    })
    .unwrap()
}

#[gpui_kit::test]
fn threads_add_nothing_to_the_diffs_height_and_t_steps_through_them(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    let without = diff_height(cx, handle);

    let mut second = cx.new_app();
    let (_github, _environment, handle, _view) = reviewer_with_account(&mut second);
    let with = diff_height(&mut second, handle);
    assert_eq!(
        with, without,
        "a thread under its line and a count on its file cost the diff nothing"
    );
    press(&mut second, handle, "t");
    press(&mut second, handle, "t");
    settle_until(&mut second, handle, |window| {
        window.try_find("proofread-thread/github/1003").is_some()
    });
    second
        .update_window(handle, |_, window, _| {
            let card = label_of(window, "proofread-thread/github/1003").unwrap();
            assert!(
                card.contains("Selected thread"),
                "visible selection: {card}"
            );
            let notice = label_of(window, "proofread-thread-notice").unwrap();
            assert!(
                notice.starts_with("GitHub thread 2 of 3: file docs/notes.md"),
                "{notice}"
            );
            let diff = window.find("diff-body").bounds();
            assert!(
                diff.size.height >= gpui_kit::px(120.),
                "the diff keeps room beside a file's thread: {diff:?}"
            );
        })
        .unwrap();
    press(&mut second, handle, "t");
    second
        .update_window(handle, |_, window, _| {
            let notice = label_of(window, "proofread-thread-notice").unwrap();
            assert!(
                notice.contains("thread 3 of 3") || notice.contains("GitHub thread 3 of 3"),
                "{notice}"
            );
            assert!(notice.contains("Threads tab"), "{notice}");
            assert!(window.try_find("proofread-threads-tab").is_some());
        })
        .unwrap();
    press(&mut second, handle, "t");
    second
        .update_window(handle, |_, window, _| {
            let notice = label_of(window, "proofread-thread-notice").unwrap();
            assert!(
                notice.starts_with("GitHub thread 1 of 3")
                    && notice.contains("Back at the first thread"),
                "{notice}"
            );
            let diff = window.find("diff-body").bounds();
            assert!(diff.size.height >= gpui_kit::px(120.), "{diff:?}");
        })
        .unwrap();
}

#[gpui_kit::test]
fn a_provider_that_reads_but_does_not_reply_offers_no_reply(cx: &mut TestAppContext) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment =
        Environment::new(github.url()).with_github_operations("[\"open\", \"threads\"]");
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    press(cx, handle, "t");
    support::run_command_via(cx, handle, "Reply to thread…");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-thread-reply/github/1001")
                .is_none(),
            "no reply button on a thread that cannot be answered"
        );
        assert!(
            label_of(window, "proofread-thread-no-reply/github/1001")
                .unwrap()
                .contains("does not support replies"),
            "the card says so"
        );
        assert!(window.try_find("proofread-reply-editor").is_none());
        assert_eq!(
            label_of(window, "proofread-thread-notice").as_deref(),
            Some(
                "GitHub does not support replies from Proofread, so there is nothing to reply \
                 with here. Your findings and the diff are unaffected."
            )
        );
    })
    .unwrap();
}

const NEWER_HEAD_SHA: &str = "1234567890abcdef1234567890abcdef12345678";
const NEWER_BASE_SHA: &str = "fedcba0987654321fedcba0987654321fedcba09";

fn pushed_pull_request(head_sha: &'static str, base_sha: &'static str) -> PullRequest {
    let mut pull = pull_request();
    pull.head_sha = head_sha;
    pull.base_sha = base_sha;
    pull.files[0].new = Some("fn zero() {}\nfn one() {}\nfn two_reader() {}\n");
    pull
}

fn rewritten_pull_request(head_sha: &'static str) -> PullRequest {
    let mut pull = pull_request();
    pull.head_sha = head_sha;
    pull.files[0].new = Some("fn zero() {}\nfn different() {}\n");
    pull
}

fn look_again(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for _ in 0..12 {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn revision_notice(window: &gpui_kit::Window) -> Option<String> {
    label_of(window, "proofread-revision-notice")
}

#[gpui_kit::test]
fn a_push_to_a_pull_request_is_announced_by_one_read_and_changes_nothing_on_screen(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    press(cx, handle, "shift-c");
    type_text(cx, handle, "half a thought");
    let before = cx
        .update_window(handle, |_, window, _| {
            (
                pinned_head_of(window),
                label_of(window, "proofread-file-indicator"),
                visible_label(window, "fn two_reader() {}"),
            )
        })
        .unwrap();
    github.clear_received();

    github.advance(pushed_pull_request(NEWER_HEAD_SHA, BASE_SHA));
    look_again(cx, handle);
    let expected = format!(
        "GitHub has a newer head: {} → {}",
        &HEAD_SHA[..7],
        &NEWER_HEAD_SHA[..7]
    );
    settle_until(cx, handle, |window| {
        revision_notice(window).as_deref() == Some(expected.as_str())
    });
    cx.update_window(handle, |_, window, _| {
        let input = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Finding text"))
            .expect("the finding editor is still open");
        assert_eq!(input.value(), Some("half a thought"));
        assert_eq!(input.focused(), Some(true), "the editor keeps the keyboard");
        assert_eq!(
            (
                pinned_head_of(window),
                label_of(window, "proofread-file-indicator"),
                visible_label(window, "fn two_reader() {}"),
            ),
            before,
            "the review on screen is exactly what it was"
        );
        assert!(
            !visible_label(window, "fn zero() {}"),
            "the pushed text is not shown"
        );
    })
    .unwrap();

    let received = github.received();
    assert!(
        received.iter().all(|request| request.method == "GET"),
        "{received:?}"
    );
    assert_eq!(
        received
            .iter()
            .map(|request| request.target.as_str())
            .collect::<Vec<_>>(),
        ["/repos/octo/proofread/pulls/12"],
        "one read of the pull request itself and nothing else"
    );

    github.advance(pushed_pull_request(NEWER_HEAD_SHA, NEWER_BASE_SHA));
    look_again(cx, handle);
    let expected = format!(
        "GitHub has a newer base and head: base {} → {}, head {} → {}",
        &BASE_SHA[..7],
        &NEWER_BASE_SHA[..7],
        &HEAD_SHA[..7],
        &NEWER_HEAD_SHA[..7]
    );
    settle_until(cx, handle, |window| {
        revision_notice(window).as_deref() == Some(expected.as_str())
    });
}

#[gpui_kit::test]
fn a_pull_request_is_checked_on_command_and_a_failed_check_is_a_state_not_an_error(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    support::run_command_via(cx, handle, "Check for a newer revision");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-checked").as_deref()
            == Some("Checked just now: the pull request is where this review is pinned.")
    });

    github.stop();
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("proofread-revision-check").is_none());
        support::run_command(window, cx, "check for a newer revision")
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-check-failed")
            .is_some_and(|text| text.starts_with("Could not check for new revisions"))
    });
    cx.update_window(handle, |_, window, _| {
        assert!(visible_label(window, "fn two_reader() {}"));
        assert!(window.try_find("proofread-detail-error").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_update_whose_line_is_gone_keeps_a_finding_as_it_was_rather_than_moving_it(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_with_account(cx);
    confirmation_for(cx, handle, REPLY);
    press(cx, handle, "escape");
    press(cx, handle, "escape");
    press(cx, handle, "c");
    type_text(cx, handle, "Why two readers?");
    press(cx, handle, "secondary-enter");
    github.clear_received();

    github.advance(rewritten_pull_request(NEWER_HEAD_SHA));
    look_again(cx, handle);
    settle_until(cx, handle, |window| revision_notice(window).is_some());
    press(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
    });

    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .unwrap();
    cx.update_window(handle, |_, window, _| {
        let rows = support::finding_rows(window);
        assert_eq!(rows.len(), 1, "one finding, kept: {rows:?}");
        let row = &rows[0].1;
        assert!(
            row.contains("Why two readers?"),
            "its words are kept: {row}"
        );
        assert!(
            row.contains("not found in this review"),
            "it is not silently moved to another line: {row}"
        );
        assert!(
            !row.contains("fn zero() {") && !row.contains("fn different() {"),
            "it inherits no confidence from the rewritten line: {row}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn updating_a_pull_request_reads_the_newer_one_keeps_findings_and_unsent_replies(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_with_account(cx);
    confirmation_for(cx, handle, REPLY);
    press(cx, handle, "escape");
    press(cx, handle, "escape");
    press(cx, handle, "c");
    type_text(cx, handle, "Why two readers?");
    press(cx, handle, "secondary-enter");
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-thread/github/1001")
                .unwrap()
                .contains("Unsent reply, not on GitHub"),
        );
    })
    .unwrap();
    github.clear_received();

    github.advance(pushed_pull_request(NEWER_HEAD_SHA, BASE_SHA));
    look_again(cx, handle);
    settle_until(cx, handle, |window| revision_notice(window).is_some());
    press(cx, handle, "secondary-shift-u");

    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
            && window.try_find("proofread-revision-notice").is_none()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            pinned_head_of(window),
            Some(format!("at {}", &NEWER_HEAD_SHA[..7])),
            "the newer head is the pinned head"
        );
        assert!(
            visible_label(window, "fn zero() {}"),
            "the newer text is shown"
        );
        let summary = label_of(window, "proofread-update-summary").unwrap();
        assert!(
            summary.starts_with(&format!(
                "Updated · head {} → {} · 1 file changed since your last read",
                &HEAD_SHA[..7],
                &NEWER_HEAD_SHA[..7]
            )),
            "{summary}"
        );
        let rows = labels_of(window, Role::ListItem);
        assert!(
            rows.iter().any(|row| row.contains("src/lib.rs")
                && row.contains("1 finding")
                && row.ends_with("changed since your last read")),
            "the file that differs is marked: {rows:?}"
        );
        assert!(
            rows.iter()
                .all(|row| !row.contains("docs/notes.md") || !row.contains("changed since")),
            "a file whose change is the same is not marked: {rows:?}"
        );
    })
    .unwrap();
    open_threads_tab(cx, handle);
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-outdated-thread/github/1001")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-outdated-thread/github/1001")
                .unwrap()
                .contains("Unsent reply, not on GitHub"),
            "the unsent reply was kept"
        );
    })
    .unwrap();
    let received = github.received();
    assert!(
        github.writes().is_empty(),
        "an update only reads: {received:?}"
    );
    assert!(
        received
            .iter()
            .any(|request| request.target.contains("/compare/")
                && request.target.contains(NEWER_HEAD_SHA)),
        "the newer revisions were read: {received:?}"
    );
    assert!(
        received
            .iter()
            .any(|request| request.target.contains("/comments")),
        "the discussion was read again for the newer head: {received:?}"
    );
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn the_diff_keeps_half_the_window_for_a_pull_request_with_the_announcement_showing(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_with_account(cx);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
    );
    github.advance(pushed_pull_request(NEWER_HEAD_SHA, NEWER_BASE_SHA));
    look_again(cx, handle);
    settle_until(cx, handle, |window| revision_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let half = window.viewport_size().height / 2.;
        let body = window.find("diff-body").bounds().size.height;
        assert!(
            body >= half,
            "the diff body keeps half the window with the announcement showing: {body:?} of {:?}",
            window.viewport_size().height
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_update_that_cannot_be_read_leaves_the_pull_request_as_it_was(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    github.advance(pushed_pull_request(NEWER_HEAD_SHA, BASE_SHA));
    look_again(cx, handle);
    settle_until(cx, handle, |window| revision_notice(window).is_some());
    let before = cx
        .update_window(handle, |_, window, _| {
            (
                pinned_head_of(window),
                label_of(window, "proofread-file-indicator"),
                visible_label(window, "fn two_reader() {}"),
            )
        })
        .unwrap();

    github.stop();
    press(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window| {
        revision_notice(window).is_some_and(|text| {
            text.starts_with("The review could not be updated:")
                && text.ends_with("It is still at the revisions you were reading.")
        })
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            (
                pinned_head_of(window),
                label_of(window, "proofread-file-indicator"),
                visible_label(window, "fn two_reader() {}"),
            ),
            before,
            "the pull request on screen is untouched"
        );
        assert!(window.try_find("proofread-update-summary").is_none());
        assert!(
            window.try_find("proofread-revision-update").is_some(),
            "trying again is offered"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_restart_after_an_update_reopens_the_updated_pull_request_and_one_that_moved_while_closed_is_announced(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, view) = open_persistent(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    github.advance(pushed_pull_request(NEWER_HEAD_SHA, BASE_SHA));
    look_again(cx, handle);
    settle_until(cx, handle, |window| revision_notice(window).is_some());
    press(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
    });
    let summary = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-update-summary")
        })
        .unwrap()
        .expect("an update summary");
    drop(view);

    let mut restarted = cx.new_app();
    let (reopened, view) = open_persistent(&mut restarted, &environment);
    settle_until(&mut restarted, reopened, |window| {
        window.try_find("proofread-review-title").is_some()
            && window.try_find("proofread-update-summary").is_some()
    });
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                pinned_head_of(window),
                Some(format!("at {}", &NEWER_HEAD_SHA[..7])),
            );
            assert_eq!(
                label_of(window, "proofread-update-summary").as_deref(),
                Some(summary.as_str())
            );
            assert!(revision_notice(window).is_none());
        })
        .unwrap();
    drop(view);

    github.advance(pushed_pull_request(
        "abcdef0123456789abcdef0123456789abcdef01",
        BASE_SHA,
    ));
    let mut again = restarted.new_app();
    let (reopened, _view) = open_persistent(&mut again, &environment);
    settle_until(&mut again, reopened, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    settle_until(&mut again, reopened, |window| {
        revision_notice(window).is_some()
    });
    again
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                pinned_head_of(window),
                Some(format!("at {}", &NEWER_HEAD_SHA[..7])),
                "still read at the revisions it was left at"
            );
            assert_eq!(
                revision_notice(window),
                Some(format!(
                    "GitHub has a newer head: {} → abcdef0",
                    &NEWER_HEAD_SHA[..7]
                ))
            );
        })
        .unwrap();
}

const NEWER_MERGE_BASE_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn open_and_cover_everything(
    cx: &mut TestAppContext,
) -> (
    GitHub,
    Environment,
    AnyWindowHandle,
    Entity<proofread::Proofread>,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-file-name-filter").is_some()
    });
    press(cx, handle, "r");
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("2 of 2 reviewed · 2 by you")
        );
    })
    .unwrap();
    (github, environment, handle, view)
}

fn update_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    look_again(cx, handle);
    settle_until(cx, handle, |window| revision_notice(window).is_some());
    press(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
            && window.try_find("proofread-revision-notice").is_none()
    });
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn file_row(window: &gpui_kit::Window, path: &str) -> String {
    let rows: Vec<String> = labels_of(window, Role::ListItem)
        .into_iter()
        .filter(|row| row.contains(path))
        .collect();
    assert_eq!(rows.len(), 1, "one row names {path}: {rows:#?}");
    rows[0].clone()
}

#[gpui_kit::test]
fn an_unrelated_push_to_a_pull_request_carries_every_mark_of_the_files_it_left_alone(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = open_and_cover_everything(cx);
    let mut pushed = pull_request();
    pushed.head_sha = NEWER_HEAD_SHA;
    pushed.files.push(PrFile {
        path: "docs/other.md",
        previous: None,
        status: "added",
        old: None,
        new: Some("Another note\n"),
    });
    github.advance(pushed);
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("2 of 3 reviewed · 2 by you")
        );
        for path in ["src/lib.rs", "docs/notes.md"] {
            let row = file_row(window, path);
            assert!(row.ends_with("reviewed"), "{row}");
            assert!(!row.contains("another look"), "{row}");
        }
        let summary = label_of(window, "proofread-update-summary").unwrap();
        assert!(!summary.contains("another look"), "{summary}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_pull_request_file_whose_head_content_changed_needs_another_look(cx: &mut TestAppContext) {
    let (github, _environment, handle, _view) = open_and_cover_everything(cx);
    github.advance(pushed_pull_request(NEWER_HEAD_SHA, BASE_SHA));
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you · 1 needs another look")
        );
        let row = file_row(window, "src/lib.rs");
        assert!(
            row.ends_with(
                "changed since your last read, needs another look: its final content changed \
                 since it was marked"
            ),
            "{row}"
        );
        assert!(file_row(window, "docs/notes.md").ends_with("reviewed"));
        let summary = label_of(window, "proofread-update-summary").unwrap();
        assert!(
            summary.contains("1 file you had reviewed changed and needs another look"),
            "{summary}"
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn a_moved_base_with_an_identical_head_file_needs_another_look_and_says_why(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = open_and_cover_everything(cx);
    let mut moved = pull_request();
    moved.base_sha = NEWER_BASE_SHA;
    moved.merge_base_sha = NEWER_MERGE_BASE_SHA;
    moved.files[0].old = Some("fn base_moved() {}\n");
    github.advance(moved);
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = file_row(window, "src/lib.rs");
        assert!(
            row.ends_with(
                "needs another look: only its baseline changed since it was marked; the final \
                 file is identical, but the diff against it is not"
            ),
            "{row}"
        );
        assert!(file_row(window, "docs/notes.md").ends_with("reviewed"));
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you · 1 needs another look")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_pull_request_file_the_new_head_renames_needs_another_look_on_its_new_row(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = open_and_cover_everything(cx);
    let mut renamed = pull_request();
    renamed.head_sha = NEWER_HEAD_SHA;
    renamed.files[0] = PrFile {
        path: "src/reader.rs",
        previous: Some("src/lib.rs"),
        status: "renamed",
        old: Some("fn one() {}\n"),
        new: Some("fn one() {}\nfn two_reader() {}\n"),
    };
    github.advance(renamed);
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = file_row(window, "src/reader.rs");
        assert!(
            row.ends_with("needs another look: the file was renamed or moved since it was marked"),
            "{row}"
        );
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you · 1 needs another look")
        );
    })
    .unwrap();
}

const SCRIPT: &str = "#!/bin/sh\necho build\n";

fn pull_request_with_a_script() -> PullRequest {
    let mut pull = pull_request();
    pull.files.push(PrFile {
        path: "tools/build.sh",
        previous: None,
        status: "changed",
        old: Some(SCRIPT),
        new: Some(SCRIPT),
    });
    pull
}

fn open_and_wait(
    cx: &mut TestAppContext,
    github: &GitHub,
) -> (Environment, AnyWindowHandle, Entity<proofread::Proofread>) {
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-file-name-filter").is_some()
    });
    (environment, handle, view)
}

#[gpui_kit::test]
fn a_mode_only_change_in_a_pull_request_is_named_as_it_is_in_a_local_review(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request_with_a_script()]).with_modes(
        "tools/build.sh",
        "100644",
        "100755",
    );
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    cx.update_window(handle, |_, window, cx| {
        let row = file_row(window, "tools/build.sh");
        assert!(
            row.contains("Mode changed 100644 → 100755 (now executable), content unchanged"),
            "{row}"
        );
        window.press("]", cx);
        window.press("]", cx);
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-file-banner/tools/build.sh").as_deref(),
            Some(
                "Mode changed 100644 → 100755 (now executable), content unchanged: tools/build.sh"
            )
        );
        assert_eq!(
            label_of(window, "proofread-header-note/tools/build.sh").as_deref(),
            Some("Now executable (mode 100644 → 100755)")
        );
        assert!(
            window.try_find("proofread-modes-unknown").is_none(),
            "the modes are known, so nothing says they are not"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_file_whose_content_and_mode_both_changed_is_read_as_an_edit(cx: &mut TestAppContext) {
    let mut pull = pull_request();
    pull.files[0].new = Some("fn one() {}\nfn two_reader() {}\n");
    let github = GitHub::serving([pull]).with_modes("src/lib.rs", "100644", "100755");
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    cx.update_window(handle, |_, window, _| {
        let row = file_row(window, "src/lib.rs");
        assert!(!row.contains("Mode changed"), "{row}");
        assert!(visible_label(window, "fn two_reader() {}"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_mark_does_not_carry_across_an_update_that_changed_the_files_mode(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    press(cx, handle, "r");
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("2 of 2 reviewed · 2 by you")
        );
    })
    .unwrap();
    let mut pushed = pull_request();
    pushed.head_sha = NEWER_HEAD_SHA;
    github.set_modes("src/lib.rs", "100644", "100755");
    github.advance(pushed);
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = file_row(window, "src/lib.rs");
        assert!(
            row.ends_with("needs another look: its file mode changed since it was marked"),
            "{row}"
        );
        assert!(file_row(window, "docs/notes.md").ends_with("reviewed"));
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you · 1 needs another look")
        );
    })
    .unwrap();
}

const MODES_UNKNOWN: &str =
    "File modes are not known for this review, so a mode-only change cannot be identified.";

fn a_review_opens_with_modes_unknown_when(
    cx: &mut TestAppContext,
    behavior: proofread_github_standin::Trees,
) {
    let github = GitHub::serving([pull_request_with_a_script()]).with_modes(
        "tools/build.sh",
        "100644",
        "100755",
    );
    github.on_trees(behavior);
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            label_of(window, "proofread-modes-unknown").as_deref(),
            Some(MODES_UNKNOWN),
            "said in the review's header, where the files are listed"
        );
        window.press("]", cx);
        window.press("]", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let caption = support::file_header_says(window, "tools/build.sh");
        assert!(
            caption.contains("No lines changed") && caption.contains("modes not known"),
            "no lines changed is not offered as the whole truth: {caption}"
        );
        assert!(!file_row(window, "tools/build.sh").contains("Mode changed"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_tree_github_cannot_show_leaves_modes_unknown_but_the_review_opens(cx: &mut TestAppContext) {
    a_review_opens_with_modes_unknown_when(cx, proofread_github_standin::Trees::Status(404));
}

#[gpui_kit::test]
fn a_truncated_tree_leaves_modes_unknown_but_the_review_opens(cx: &mut TestAppContext) {
    a_review_opens_with_modes_unknown_when(cx, proofread_github_standin::Trees::Truncated);
}

#[gpui_kit::test]
fn marks_carry_on_paths_and_contents_when_modes_are_not_known_and_the_update_says_so(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    github.on_trees(proofread_github_standin::Trees::Status(404));
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    press(cx, handle, "r");
    press(cx, handle, "r");
    let mut pushed = pull_request();
    pushed.head_sha = NEWER_HEAD_SHA;
    github.advance(pushed);
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("2 of 2 reviewed · 2 by you")
        );
        let summary = label_of(window, "proofread-update-summary").unwrap();
        assert!(
            summary.contains(
                "File modes are not known for this review, so marks were carried on paths and \
                 contents only"
            ),
            "{summary}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_mark_made_while_modes_were_known_carries_when_the_update_cannot_read_them(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-modes-unknown").is_none());
    })
    .unwrap();
    press(cx, handle, "r");
    press(cx, handle, "r");
    github.on_trees(proofread_github_standin::Trees::Status(404));
    let mut pushed = pull_request();
    pushed.head_sha = NEWER_HEAD_SHA;
    github.advance(pushed);
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("2 of 2 reviewed · 2 by you"),
            "the marks carry on paths and contents, not claiming a mode changed"
        );
        let summary = label_of(window, "proofread-update-summary").unwrap();
        assert!(
            summary.contains("File modes are not known for this review")
                && !summary.contains("mode changed"),
            "{summary}"
        );
    })
    .unwrap();
}

fn modes_after_the_directory_form_is_refused(cx: &mut TestAppContext, status: u16) {
    let github = GitHub::serving([pull_request_with_a_script()]).with_modes(
        "tools/build.sh",
        "100644",
        "100755",
    );
    github.on_trees(proofread_github_standin::Trees::RefuseDirectoryForm(status));
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    cx.update_window(handle, |_, window, _| {
        let row = file_row(window, "tools/build.sh");
        assert!(
            row.contains("Mode changed 100644 → 100755 (now executable), content unchanged"),
            "the modes were read by the documented request: {row}"
        );
        assert!(window.try_find("proofread-modes-unknown").is_none());
    })
    .unwrap();
    let trees = sorted(
        targets(&github)
            .into_iter()
            .filter(|target| target.contains("/git/trees/"))
            .collect(),
    );
    let documented = |sha: &str| format!("{API}/git/trees/{sha}?recursive=1");
    for recursive in [documented(MERGE_BASE_SHA), documented(HEAD_SHA)] {
        assert!(trees.contains(&recursive), "{recursive} in {trees:?}");
    }
    assert!(
        trees.iter().any(|target| target.contains(':')),
        "the directory form is tried first: {trees:?}"
    );
}

#[gpui_kit::test]
fn modes_are_read_by_a_documented_request_when_the_directory_form_answers_404(
    cx: &mut TestAppContext,
) {
    modes_after_the_directory_form_is_refused(cx, 404);
}

#[gpui_kit::test]
fn modes_are_read_by_a_documented_request_when_the_directory_form_answers_422(
    cx: &mut TestAppContext,
) {
    modes_after_the_directory_form_is_refused(cx, 422);
}

fn commit_id(index: usize) -> String {
    proofread_github_standin::commit_sha(index + 1)
}

fn row_of(window: &gpui_kit::Window, index: usize) -> Option<String> {
    label_of(window, &format!("proofread-pr-commit/{}", commit_id(index)))
}

fn reading(
    cx: &mut TestAppContext,
    github: &GitHub,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    let _ = github;
    let (handle, view) = open(cx, environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    (handle, view)
}

fn compare_targets(github: &GitHub) -> Vec<String> {
    targets(github)
        .into_iter()
        .filter(|target| target.contains("/compare/"))
        .collect()
}

#[gpui_kit::test]
fn the_commits_follow_the_description_oldest_first_and_are_read_only_when_wanted(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(3),
    );
    let environment = Environment::new(github.url());
    let (handle, _view) = reading(cx, &github, &environment);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-pr-commits").is_none(),
            "the commits are within reach, not in the default view"
        );
    })
    .unwrap();
    github.clear_received();

    press(cx, handle, "secondary-shift-h");
    settle_until(cx, handle, |window| row_of(window, 0).is_some());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-description").as_deref(),
            Some("Opens a pull request without a clone.\n\nIt reads the files over the API."),
            "the description comes first"
        );
        assert_eq!(
            [row_of(window, 0), row_of(window, 1), row_of(window, 2)],
            [
                Some("c000001 · Step 0 · Ada".to_owned()),
                Some("c000002 · Step 1 · Ada".to_owned()),
                Some("c000003 · Step 2 · Ada".to_owned()),
            ],
            "short id, subject and author, oldest first"
        );
        assert_eq!(
            label_of(window, "proofread-pr-commits-heading").as_deref(),
            Some("3 commits, oldest first")
        );
        assert!(window.try_find("proofread-pr-commits-truncated").is_none());
        assert!(
            window
                .try_find("proofread-pr-commit-details/0000000000000000000000000000000000000001")
                .is_none(),
            "the full id and message are on demand"
        );
    })
    .unwrap();
    assert_eq!(
        compare_targets(&github),
        [format!(
            "{API}/compare/{BASE_SHA}...{HEAD_SHA}?per_page=100"
        )],
        "the pinned comparison, one page for three commits, read when first wanted"
    );
    github.clear_received();
    press(cx, handle, "secondary-shift-h");
    press(cx, handle, "secondary-shift-h");
    cx.update_window(handle, |_, window, _| {
        assert!(row_of(window, 0).is_some());
    })
    .unwrap();
    assert!(targets(&github).is_empty(), "{:?}", targets(&github));
}

#[gpui_kit::test]
fn a_commits_full_id_message_and_time_are_reachable_by_keyboard_and_the_id_is_copyable(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(2),
    );
    let environment = Environment::new(github.url());
    let (handle, _view) = reading(cx, &github, &environment);
    press(cx, handle, "secondary-shift-h");
    settle_until(cx, handle, |window| row_of(window, 1).is_some());
    let toggle = format!("proofread-pr-commit-toggle/{}", commit_id(1));
    cx.update_window(handle, |_, window, cx| {
        let mut reached = false;
        for _ in 0..120 {
            window.render_frame(cx);
            if window
                .try_find(toggle.clone())
                .is_some_and(|button| button.focused() == Some(true))
            {
                reached = true;
                break;
            }
            window.press("tab", cx);
        }
        assert!(reached, "a commit's details are reachable with Tab");
        window.press("enter", cx);
        window.render_frame(cx);
        let id = commit_id(1);
        assert_eq!(
            label_of(window, &format!("proofread-pr-commit-id/{id}")),
            Some(format!("Commit {id}")),
            "the full id, in full"
        );
        assert_eq!(
            label_of(window, &format!("proofread-pr-commit-message/{id}")).as_deref(),
            Some("Step 1\n\nWhat step 1 does.")
        );
        assert_eq!(
            label_of(window, &format!("proofread-pr-commit-time/{id}")).as_deref(),
            Some("Authored 2026-03-04T10:00:00Z by Ada")
        );
        window.click(format!("proofread-pr-commit-copy/{id}"), cx);
    })
    .unwrap();
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(commit_id(1)), "the id is copied whole");
}

#[gpui_kit::test]
fn a_list_cut_off_by_the_providers_bound_says_how_much_is_shown(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(300),
    );
    let environment = Environment::new(github.url());
    let (handle, _view) = reading(cx, &github, &environment);
    github.clear_received();
    press(cx, handle, "secondary-shift-h");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-pr-commits-truncated").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-pr-commits-truncated").unwrap();
        assert!(
            said.contains("first 250 of 300 commits") && said.contains("GitHub"),
            "{said}"
        );
        assert_eq!(
            label_of(window, "proofread-pr-commits-heading").as_deref(),
            Some("250 commits, oldest first")
        );
        assert!(row_of(window, 0).is_some() && row_of(window, 249).is_some());
        assert!(row_of(window, 250).is_none(), "the oldest 250 are listed");
    })
    .unwrap();
    let compare = format!("{API}/compare/{BASE_SHA}...{HEAD_SHA}?per_page=100");
    assert_eq!(
        sorted(compare_targets(&github)),
        sorted(vec![
            compare.clone(),
            format!("{compare}&page=2"),
            format!("{compare}&page=3"),
        ]),
        "three pages of 100 commits, the first saying how many there are"
    );
}

#[gpui_kit::test]
fn commits_that_cannot_be_read_say_so_leave_the_rest_working_and_can_be_retried(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(2),
    );
    let environment = Environment::new(github.url());
    let (handle, _view) = reading(cx, &github, &environment);
    github.fail_comparisons(Some(503));
    press(cx, handle, "secondary-shift-h");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-commits-failed").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-commits-failed").unwrap();
        assert!(
            said.contains("could not be listed") && said.contains("HTTP 503"),
            "{said}"
        );
        assert!(
            window.try_find("proofread-commits-unsupported").is_none()
                && window.try_find("proofread-commits-loading").is_none(),
            "a failure is not unsupported and not still loading"
        );
        assert_eq!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some("File 1 of 2"),
            "the files are unaffected"
        );
        assert!(
            label_of(window, "proofread-review-description").is_some(),
            "so is the description"
        );
    })
    .unwrap();
    github.fail_comparisons(None);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-commits-retry", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| row_of(window, 0).is_some());
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-commits-failed").is_none());
        assert!(row_of(window, 1).is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_provider_that_does_not_list_commits_is_never_asked_and_is_named_in_the_words(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(2),
    );
    let environment = Environment::new(github.url())
        .with_github_declaration("[\"open\", \"threads\"]", "Fable Forge");
    let (handle, _view) = reading(cx, &github, &environment);
    github.clear_received();
    press(cx, handle, "secondary-shift-h");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-commits-unsupported").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-commits-unsupported").unwrap();
        assert!(
            said.starts_with("Fable Forge does not list a pull request's commits"),
            "the provider's own title, not a hard-coded one: {said}"
        );
        assert!(!said.contains("GitHub"), "{said}");
        assert!(row_of(window, 0).is_none());
        assert!(
            label_of(window, "proofread-review-description").is_some(),
            "everything else keeps working"
        );
    })
    .unwrap();
    assert!(
        targets(&github).is_empty(),
        "a provider that does not declare commits is never asked: {:?}",
        targets(&github)
    );
}

#[gpui_kit::test]
fn the_list_stays_on_the_pinned_head_when_the_head_moves_and_follows_the_pins_after_an_update(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()])
        .with_commits("octo", "proofread", HEAD_SHA, many_commits(3))
        .with_commits("octo", "proofread", NEWER_HEAD_SHA, many_commits(5));
    let environment = Environment::new(github.url());
    let (handle, _view) = reading(cx, &github, &environment);

    github.advance(pushed_pull_request(NEWER_HEAD_SHA, BASE_SHA));
    look_again(cx, handle);
    settle_until(cx, handle, |window| revision_notice(window).is_some());
    github.clear_received();
    press(cx, handle, "secondary-shift-h");
    settle_until(cx, handle, |window| row_of(window, 0).is_some());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-pr-commits-heading").as_deref(),
            Some("3 commits, oldest first"),
            "the pinned head's commits, not the pull request's current ones"
        );
    })
    .unwrap();
    let asked = compare_targets(&github);
    assert_eq!(
        asked,
        [format!(
            "{API}/compare/{BASE_SHA}...{HEAD_SHA}?per_page=100"
        )],
        "the pinned comparison"
    );

    update_pull_request(cx, handle);
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-pr-commits-heading").as_deref()
            == Some("5 commits, oldest first")
    });
    assert!(
        compare_targets(&github)
            .iter()
            .any(|target| target.contains(&format!("{BASE_SHA}...{NEWER_HEAD_SHA}"))),
        "{:?}",
        compare_targets(&github)
    );
}

const API: &str = "/repos/octo/proofread";

fn big_pull_request(files: usize) -> PullRequest {
    PullRequest {
        title: "Rename everything",
        body: Some("A sweeping change."),
        head_ref: "sweep",
        files: many_files(files, 30),
        ..pull_request()
    }
}

fn targets(github: &GitHub) -> Vec<String> {
    github
        .received()
        .into_iter()
        .map(|request| request.target)
        .collect()
}

/// Reads are made side by side, so their order is not a fact to assert.
fn sorted(mut targets: Vec<String>) -> Vec<String> {
    targets.sort();
    targets
}

/// The last of 250 files in the file tree's order: the highest number in the
/// last of the 30 directories.
const LAST: &str = "src/d29/file239.rs";

#[gpui_kit::test]
fn a_pull_request_of_250_files_and_120_commits_lists_every_file_from_the_first_page_of_its_comparison(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([big_pull_request(250)]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(120),
    );
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some("File 1 of 250"),
            "every file is listed"
        );
    })
    .unwrap();

    // Opening read the comparison once: GitHub pages its commits, and puts every
    // changed file (up to 300) on the first page, so no later page is asked for
    // however many commits there are, and none is mistaken for a file list.
    let opened = targets(&github);
    let compare = format!("{API}/compare/{BASE_SHA}...{HEAD_SHA}?per_page=100");
    assert_eq!(
        opened
            .iter()
            .filter(|target| target.starts_with(&format!("{API}/compare/")))
            .cloned()
            .collect::<Vec<_>>(),
        [compare],
        "the comparison is read once: {opened:?}"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-files-note").is_none(),
            "the list is whole: the pull request says it changes 250 files"
        );
    })
    .unwrap();
    let read = files_read(&opened);
    assert!(
        read.contains("src/d00/file000.rs") && read.len() <= 20,
        "the files near the view were read, not 250 of them: {read:?}"
    );
    assert!(
        opened
            .iter()
            .filter(|target| target.contains("/contents/"))
            .count()
            <= 40,
        "two sides each, for the files near the view only: {opened:?}"
    );
    let trees: Vec<_> = opened
        .iter()
        .filter(|target| target.contains("/git/trees/"))
        .collect();
    assert_eq!(
        trees.len(),
        2,
        "30 directories are more than are read one by one, so one recursive tree a side: {trees:?}"
    );
    assert!(trees.iter().all(|target| target.ends_with("?recursive=1")));

    github.clear_received();
    press(cx, handle, "end");
    settle_until(cx, handle, |window| {
        visible_label(window, "fn new_239() {}")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some("File 250 of 250")
        );
    })
    .unwrap();
    let read = targets(&github);
    for side in [MERGE_BASE_SHA, HEAD_SHA] {
        assert!(
            read.contains(&format!("{API}/contents/{LAST}?ref={side}")),
            "the last file's sides were read when it was chosen: {read:?}"
        );
    }
    assert!(
        files_read(&read).len() <= 20,
        "and only files near the view with it, not the 249 passed: {read:?}"
    );
}

fn files_read(targets: &[String]) -> std::collections::BTreeSet<String> {
    targets
        .iter()
        .filter_map(|target| target.strip_prefix(&format!("{API}/contents/")))
        .filter_map(|rest| rest.split('?').next())
        .map(str::to_owned)
        .collect()
}

#[gpui_kit::test]
fn a_pull_request_over_what_github_lists_says_it_is_too_large_in_words(cx: &mut TestAppContext) {
    // GitHub lists exactly 300 of the 350 files and says nothing in the
    // comparison; the pull request itself counts all 350.
    let github = GitHub::serving([big_pull_request(350)]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-too-large").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-forge-too-large").unwrap();
        for part in ["350 files", "at most 300 files", "cannot be opened in full"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(
            window.try_find("proofread-forge-error").is_none(),
            "a pull request that is too large is not a generic failure"
        );
        assert!(window.try_find("proofread-file-indicator").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_comparison_listing_fewer_files_than_the_pull_request_changes_says_both_numbers(
    cx: &mut TestAppContext,
) {
    // 280 files are within what a review carries, but this comparison listed
    // only 250 of them: the list is not the pull request.
    let github = GitHub::serving([big_pull_request(280)]).capping_compare_at(250);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-too-large").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-forge-too-large").unwrap();
        for part in ["280 files", "250"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(window.try_find("proofread-file-indicator").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_list_of_exactly_300_files_for_revisions_that_are_not_the_current_ones_may_be_cut_off(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([big_pull_request(300)]);
    let environment = Environment::new(github.url());
    let (handle, view) = open_persistent(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some("File 1 of 300")
        );
        assert!(window.try_find("proofread-files-note").is_none());
    })
    .unwrap();
    drop(view);

    // It moves while the window is closed. Reopened, it is read at the
    // revisions it was left at, whose file count GitHub's pull request no
    // longer gives: exactly 300 listed files may be all, or the first of more.
    let mut pushed = big_pull_request(300);
    pushed.head_sha = NEWER_HEAD_SHA;
    github.advance(pushed);
    let mut restarted = cx.new_app();
    let (reopened, _view) = open_persistent(&mut restarted, &environment);
    settle_until(&mut restarted, reopened, |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-file-indicator").as_deref(),
                Some("File 1 of 300"),
                "still read at the revisions it was left at"
            );
            let note =
                label_of(window, "proofread-files-note").expect("a statement near the file count");
            assert!(
                note.contains("may be cut off") && note.contains("300"),
                "{note}"
            );
            assert!(
                window.try_find("proofread-forge-too-large").is_none(),
                "not the refusal: the review is open"
            );
        })
        .unwrap();
}

#[gpui_kit::test]
fn a_finding_on_a_line_of_a_file_late_in_a_large_pull_request_is_accepted_and_sent(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([big_pull_request(250)])
        .with_patch(LAST, "@@ -1 +1,2 @@\n fn old_239() {}\n+fn new_239() {}");
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    press(cx, handle, "end");
    settle_until(cx, handle, |window| {
        visible_label(window, "fn new_239() {}")
    });

    press(cx, handle, "c");
    type_text(cx, handle, "THIRD: why is this renamed?");
    press(cx, handle, "secondary-enter");
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    // The summary first: the request is prepared once the verdict is chosen,
    // so the diff is read once.
    cx.update_window(handle, |_, window, cx| {
        support::focus_finish_summary(window, cx)
    })
    .unwrap();
    type_text(cx, handle, "One question.");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    github.clear_received();
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-finish-verdict/comment", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
            || window.try_find("proofread-finish-outcome").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-ready").is_some(),
            "the line is in GitHub's diff, whose files are all on its first page: {:?}",
            label_of(window, "proofread-finish-outcome")
        );
    })
    .unwrap();
    let checked: Vec<_> = targets(&github)
        .into_iter()
        .filter(|target| target.contains("/compare/"))
        .collect();
    assert_eq!(
        checked,
        [format!(
            "{API}/compare/{BASE_SHA}...{HEAD_SHA}?per_page=100"
        )],
        "the diff was read once, from its first page"
    );

    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
            || window.try_find("proofread-finish-outcome").is_some()
    });
    let posts = github.review_posts();
    assert_eq!(posts.len(), 1, "one review was sent");
    let sent: serde_json::Value = serde_json::from_str(posts[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(
        sent["comments"],
        serde_json::json!([{
            "path": LAST, "line": 2, "side": "RIGHT", "body": "THIRD: why is this renamed?"
        }])
    );
}

#[gpui_kit::test]
fn a_mode_only_file_of_a_large_pull_request_is_named_before_its_content_is_read(
    cx: &mut TestAppContext,
) {
    let mut pull = PullRequest {
        files: many_files(60, 5),
        ..big_pull_request(0)
    };
    pull.files.insert(
        0,
        PrFile {
            path: "bin/run.sh",
            previous: None,
            status: "changed",
            old: Some(SCRIPT),
            new: Some(SCRIPT),
        },
    );
    let github = GitHub::serving([pull]).with_modes("bin/run.sh", "100644", "100755");
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    cx.update_window(handle, |_, window, _| {
        let row = file_row(window, "bin/run.sh");
        assert!(
            row.contains("Mode changed 100644 → 100755 (now executable), content unchanged"),
            "{row}"
        );
        assert!(
            window.try_find("proofread-modes-unknown").is_none(),
            "the modes were read, a directory at a time"
        );
    })
    .unwrap();
    assert!(
        targets(&github)
            .iter()
            .any(|target| target.contains("/git/trees/") && target.contains(':')),
        "few directories are read one by one: {:?}",
        targets(&github)
    );
}

#[gpui_kit::test]
fn updating_a_large_pull_request_reads_the_newer_comparison_once(cx: &mut TestAppContext) {
    let github = GitHub::serving([big_pull_request(250)]);
    let (_environment, handle, _view) = open_and_wait(cx, &github);
    let mut pushed = big_pull_request(250);
    pushed.head_sha = NEWER_HEAD_SHA;
    github.advance(pushed);
    github.clear_received();
    update_pull_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some("File 1 of 250")
        );
        assert_eq!(
            pinned_head_of(window),
            Some(format!("at {}", &NEWER_HEAD_SHA[..7]))
        );
    })
    .unwrap();
    let compared: Vec<_> = targets(&github)
        .into_iter()
        .filter(|target| target.contains("/compare/") && target.contains(NEWER_HEAD_SHA))
        .collect();
    assert_eq!(
        compared,
        [format!(
            "{API}/compare/{BASE_SHA}...{NEWER_HEAD_SHA}?per_page=100"
        )],
        "the newer comparison was read once, from its first page"
    );
}

#[gpui_kit::test]
fn a_file_whose_content_cannot_be_read_stays_listed_and_says_why(cx: &mut TestAppContext) {
    let mut pull = big_pull_request(60);
    pull.files[0].new = None;
    let github = GitHub::serving([pull]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-read-problem").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-file-read-problem").unwrap();
        assert!(
            said.contains("src/d00/file000.rs") && said.contains("HTTP 404"),
            "{said}"
        );
        assert_eq!(
            label_of(window, "proofread-file-reading/src/d00/file000.rs"),
            Some(said),
            "the file's header says it too"
        );
        assert_eq!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some("File 1 of 60"),
            "the file stays listed, and the others read"
        );
    })
    .unwrap();
    let reads = targets(&github)
        .iter()
        .filter(|target| target.contains("/contents/"))
        .count();
    let asked = |path: &str| {
        targets(&github)
            .iter()
            .filter(|target| target.contains(&format!("/contents/{path}?")))
            .count()
    };
    let first_asked = asked("src/d00/file000.rs");
    press(cx, handle, "]");
    press(cx, handle, "[");
    assert_eq!(
        asked("src/d00/file000.rs"),
        first_asked,
        "the file that could not be read is not asked for again"
    );
    assert!(
        targets(&github)
            .iter()
            .filter(|target| target.contains("/contents/"))
            .count()
            > reads,
        "the next one is"
    );
}

fn many_files_path(n: usize) -> String {
    format!("src/d{:02}/file{n:03}.rs", n % 30)
}

fn headers_while_files_are_read(
    cx: &mut TestAppContext,
    pull: PullRequest,
) -> (GitHub, AnyWindowHandle, Vec<(usize, String)>) {
    let github = GitHub::serving([pull]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    github.delay_contents(std::time::Duration::from_millis(300));
    // The reads the move starts begin when the closure that moved ends, and run
    // when the window next waits: the closure after it sees them open.
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..8 {
            window.press("]", cx);
            window.render_frame(cx);
        }
    })
    .unwrap();
    let said = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (0..60)
                .filter_map(|n| {
                    label_of(
                        window,
                        &format!("proofread-file-reading/{}", many_files_path(n)),
                    )
                    .map(|said| (n, said))
                })
                .filter(|(_, said)| said == "Reading this file\u{2026}")
                .collect::<Vec<_>>()
        })
        .unwrap();
    (github, handle, said)
}

#[gpui_kit::test]
fn a_file_whose_content_is_being_read_says_so_in_its_header_until_it_arrives(
    cx: &mut TestAppContext,
) {
    let (_github, handle, said) = headers_while_files_are_read(cx, big_pull_request(60));
    assert!(!said.is_empty(), "a file being read says so: {said:?}");
    let header = format!("proofread-file-reading/{}", many_files_path(said[0].0));
    settle_until(cx, handle, |window| label_of(window, &header).is_none());
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-file-read-problem").is_none(),
            "nothing went wrong"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_file_read_that_fails_replaces_the_reading_header_with_its_problem(cx: &mut TestAppContext) {
    let mut pull = big_pull_request(60);
    for file in &mut pull.files[6..] {
        file.new = None;
    }
    let (_github, handle, said) = headers_while_files_are_read(cx, pull);
    let (failing, _) = said
        .iter()
        .find(|(number, _)| *number >= 6)
        .unwrap_or_else(|| panic!("a file with no content is being read: {said:?}"));
    let path = many_files_path(*failing);
    let header = format!("proofread-file-reading/{path}");
    settle_until(cx, handle, |window| {
        label_of(window, &header).is_some_and(|said| said != "Reading this file\u{2026}")
    });
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, &header).unwrap();
        assert!(
            said.contains(&path) && said.contains("HTTP 404"),
            "the problem takes the header's place: {said}"
        );
    })
    .unwrap();
}

fn lost_reply(
    cx: &mut TestAppContext,
    behavior: ReplyBehavior,
) -> (GitHub, Environment, AnyWindowHandle) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url());
    let (handle, view) = open_persistent(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    start_reply(cx, handle, REPLY);
    github.on_reply(behavior);
    let problem = post_and_wait_for_problem(cx, handle);
    assert!(problem.starts_with("Reply NOT confirmed."), "{problem}");
    press(cx, handle, "escape");
    drop(view);
    (github, environment, handle)
}

fn restarted_on_the_thread(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (TestAppContext, AnyWindowHandle) {
    let mut restarted = cx.new_app();
    let (reopened, _view) = open_persistent(&mut restarted, environment);
    settle_until(&mut restarted, reopened, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    (restarted, reopened)
}

fn click_on_card(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    for _ in 0..20 {
        window.render_frame(cx);
        if window
            .try_find(id.to_owned())
            .is_some_and(|button| button.visible())
        {
            break;
        }
        window.scroll(
            "diff-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-120.))),
            cx,
        );
    }
    window.click(id.to_owned(), cx);
    window.render_frame(cx);
}

fn thread_card(window: &gpui_kit::Window) -> String {
    label_of(window, "proofread-thread/github/1001").expect("the thread's card")
}

#[gpui_kit::test]
fn the_not_confirmed_controls_are_compact_and_keyboard_focus_brings_them_into_view(
    cx: &mut TestAppContext,
) {
    let (_github, _environment, handle) = lost_reply(cx, ReplyBehavior::AcceptThenDrop);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = window
            .find("proofread-thread-unconfirmed/github/1001")
            .bounds();
        let on = window
            .find("proofread-thread-settle-on/github/1001")
            .bounds();
        let discard = window.find("proofread-thread-discard/github/1001").bounds();
        assert!(
            notice.size.height <= gpui_kit::px(84.),
            "the explanation keeps to four lines: {notice:?}"
        );
        assert!(
            discard.bottom() - on.top() <= gpui_kit::px(52.),
            "the buttons are one row that wraps at most once: {on:?} {discard:?}"
        );
    })
    .unwrap();
    for id in [
        "proofread-thread-settle-on/github/1001",
        "proofread-thread-settle-off/github/1001",
        "proofread-thread-discard/github/1001",
    ] {
        cx.update_window(handle, |_, window, cx| {
            for _ in 0..200 {
                window.render_frame(cx);
                if window.try_find(id.to_owned()).and_then(|e| e.focused()) == Some(true) {
                    break;
                }
                window.press("tab", cx);
            }
            window.render_frame(cx);
            window.render_frame(cx);
            let button = window.find(id.to_owned());
            assert_eq!(button.focused(), Some(true), "{id} has the keyboard");
            assert!(
                button.visible() && button.bounds().bottom() <= window.viewport_size().height,
                "{id} is on screen once it has the keyboard: {:?} in {:?}",
                button.bounds(),
                window.viewport_size()
            );
        })
        .unwrap();
    }
}

fn click_by_id(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.click(id.to_owned(), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_handoff_command_still_works_after_the_threads_tab_was_used(cx: &mut TestAppContext) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url());
    let (handle, _view) = open_persistent(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    open_threads_tab(cx, handle);
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-thread-row/github/1004")
            .is_some()
    });
    click_by_id(cx, handle, "proofread-thread-row/github/1003");
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-copy").is_some()
    });
}

#[gpui_kit::test]
fn a_reply_that_got_no_answer_stays_not_confirmed_after_a_restart_and_can_be_settled(
    cx: &mut TestAppContext,
) {
    let (github, environment, handle) = lost_reply(cx, ReplyBehavior::AcceptThenDrop);

    cx.update_window(handle, |_, window, _| {
        let card = thread_card(window);
        assert!(card.contains("Sent, not confirmed"), "{card}");
        assert!(card.contains("it may already be on GitHub"), "{card}");
        assert!(!card.contains("Unsent reply"), "{card}");
        assert!(!card.contains("Reply sent to GitHub"), "{card}");
    })
    .unwrap();

    let (mut app, reopened) = restarted_on_the_thread(cx, &environment);
    app.update_window(reopened, |_, window, _| {
        let card = thread_card(window);
        assert!(card.contains("Sent, not confirmed"), "{card}");
        assert!(card.contains("it may already be on GitHub"), "{card}");
        assert!(!card.contains("Unsent reply"), "{card}");
        assert!(
            card.contains("This thread now shows a comment from grace with exactly this text"),
            "the hint: {card}"
        );
    })
    .unwrap();
    assert_eq!(github.writes().len(), 1, "the restart sent nothing");

    click_by_id(&mut app, reopened, "proofread-thread-reply/github/1001");
    press(&mut app, reopened, "secondary-enter");
    settle_until(&mut app, reopened, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    app.update_window(reopened, |_, window, _| {
        let warning = label_of(window, "proofread-reply-confirm-unconfirmed")
            .expect("the confirmation carries the warning");
        assert!(
            warning.contains("not confirmed") && warning.contains("second copy"),
            "{warning}"
        );
    })
    .unwrap();
    press(&mut app, reopened, "escape");
    press(&mut app, reopened, "escape");
    assert_eq!(
        github.writes().len(),
        1,
        "cancelling the confirmation sends nothing"
    );

    app.update_window(reopened, |_, window, cx| {
        click_on_card(window, cx, "proofread-thread-settle-on/github/1001");
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(reopened, |_, window, cx| {
        window.render_frame(cx);
        let card = thread_card(window);
        assert!(
            !card.contains("Sent, not confirmed") && !card.contains("Unsent reply"),
            "{card}"
        );
    })
    .unwrap();
    assert_eq!(github.writes().len(), 1, "settling sent nothing");
    let (mut again, again_handle) = restarted_on_the_thread(&mut app, &environment);
    again
        .update_window(again_handle, |_, window, _| {
            let card = thread_card(window);
            assert!(
                !card.contains("Sent, not confirmed") && !card.contains("Unsent reply"),
                "it stays settled: {card}"
            );
        })
        .unwrap();
}

#[gpui_kit::test]
fn a_not_confirmed_reply_that_is_not_there_becomes_an_ordinary_unsent_reply_again(
    cx: &mut TestAppContext,
) {
    let (github, environment, handle) = lost_reply(cx, ReplyBehavior::Drop);
    cx.update_window(handle, |_, window, _| {
        assert!(thread_card(window).contains("Sent, not confirmed"));
    })
    .unwrap();
    let (mut app, reopened) = restarted_on_the_thread(cx, &environment);
    app.update_window(reopened, |_, window, cx| {
        assert!(thread_card(window).contains("Sent, not confirmed"));
        click_on_card(window, cx, "proofread-thread-settle-off/github/1001");
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(reopened, |_, window, cx| {
        window.render_frame(cx);
        let card = thread_card(window);
        assert!(
            card.contains("Unsent reply, not on GitHub") && !card.contains("Sent, not confirmed"),
            "{card}"
        );
    })
    .unwrap();
    click_by_id(&mut app, reopened, "proofread-thread-reply/github/1001");
    press(&mut app, reopened, "secondary-enter");
    settle_until(&mut app, reopened, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    app.update_window(reopened, |_, window, _| {
        assert!(
            window
                .try_find("proofread-reply-confirm-unconfirmed")
                .is_none()
        );
    })
    .unwrap();
    assert_eq!(github.writes().len(), 1);
}

#[gpui_kit::test]
fn a_not_confirmed_reply_can_be_discarded(cx: &mut TestAppContext) {
    let (_github, environment, _handle) = lost_reply(cx, ReplyBehavior::Drop);
    let (mut app, reopened) = restarted_on_the_thread(cx, &environment);
    app.update_window(reopened, |_, window, cx| {
        click_on_card(window, cx, "proofread-thread-discard/github/1001");
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(reopened, |_, window, cx| {
        window.render_frame(cx);
        let card = thread_card(window);
        assert!(
            !card.contains("Sent, not confirmed") && !card.contains("Unsent reply"),
            "{card}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_pull_request_has_one_header_row_with_its_number_branches_head_and_commands(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1400.), gpui_kit::px(880.)),
    );
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let header = window.find("proofread-review-header").bounds();
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the pull request reader")
        );
        assert_eq!(
            window.find("proofread-review-detail").label(),
            Some(format!("#12 · pr-reader into main · at {}", &HEAD_SHA[..7]).as_str()),
            "the number, the branches and the pinned head are one detail line"
        );
        for chip in [
            "proofread-review-number",
            "proofread-review-branches",
            "proofread-review-pinned-head",
        ] {
            assert!(window.try_find(chip).is_none(), "{chip} is no chip");
        }
        assert!(
            window
                .find_all_by_role(Role::Label)
                .into_iter()
                .filter(|element| header.contains(&element.bounds().center()))
                .filter_map(|element| support::name(&element).map(str::to_owned))
                .all(|label| !label.contains(HEAD_SHA)),
            "no label in the header is a whole id"
        );
        assert_eq!(
            window.find("proofread-finish-review").label(),
            Some("Finish review…")
        );
        for id in ["proofread-review-detail", "proofread-finish-review"] {
            let bounds = window.find(id).bounds();
            assert!(
                bounds.origin.y >= header.origin.y && bounds.bottom() <= header.bottom(),
                "{id} is in the header"
            );
        }
        let title = window.find("proofread-review-title").bounds();
        assert!(
            title.bottom() <= header.top(),
            "the path names the review, above the header"
        );
        let row = window.find("proofread-review-header").bounds();
        for id in [
            "proofread-review-detail",
            "proofread-file-indicator",
            "proofread-finish-review",
        ] {
            let centre = window.find(id).bounds().center();
            assert!(
                centre.y >= row.top() && centre.y <= row.bottom(),
                "at 1400 px {id} (centre {centre:?}) is in {row:?}: one header row"
            );
        }
        assert!(
            window.try_find("proofread-revision-update").is_none(),
            "the pull request has not moved, so nothing is there to update"
        );
        window.click("proofread-finish-review", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-finish").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_check_that_could_not_be_made_is_said_in_the_header_row(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    drop(github);
    support::run_command_via(cx, handle, "Check for a newer revision");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-revision-check-failed").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let header = window.find("proofread-review-header").bounds();
        let said = window.find("proofread-revision-check-failed").bounds();
        assert!(
            said.origin.y >= header.origin.y && said.bottom() <= header.bottom(),
            "the failed check is said in the header row, not in a strip above the diff"
        );
        assert!(window.try_find("proofread-revision-retry").is_some());
    })
    .unwrap();
}

const WAITING_CHOICE: &str = "proofread-waiting-choice/";
const WAITING_STATUS: &str = "proofread-waiting-status";

fn repository_with_remote(remote: Option<&str>) -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("a temporary repository");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository =
        git2::Repository::init_opts(directory.path(), &options).expect("a new repository");
    std::fs::write(directory.path().join("notes.txt"), "alpha\n").expect("a file");
    let mut index = repository.index().expect("an index");
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .expect("stage the file");
    let tree = repository
        .find_tree(index.write_tree().expect("a tree"))
        .expect("the tree");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Add notes",
            &tree,
            &[],
        )
        .expect("a commit");
    support::match_files_to_head(&repository);
    if let Some(remote) = remote {
        repository.remote("origin", remote).expect("a remote");
    }
    directory
}

fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    window.render_frame(cx);
    support::run_command(window, cx, "switch repository");
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

fn open_repository_in(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    repository: &tempfile::TempDir,
) {
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, repository.path())
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/main")
            .is_some()
    });
}

fn open_review_picker(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-review-switch", cx);
    window.render_frame(cx);
    assert!(
        window.try_find("proofread-picker").is_some(),
        "the review picker opens"
    );
}

fn close_review_picker(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.press("escape", cx);
    window.render_frame(cx);
    assert!(
        window.try_find("proofread-picker").is_none(),
        "Esc closes the review picker"
    );
}

fn waiting_numbers(window: &gpui_kit::Window) -> Vec<String> {
    let mut numbers: Vec<String> = Vec::new();
    for element in window.elements() {
        let Some(id) = element.path().last().map(ToString::to_string) else {
            continue;
        };
        if let Some(number) = id.strip_prefix(WAITING_CHOICE)
            && !numbers.iter().any(|seen| seen == number)
        {
            numbers.push(number.to_owned());
        }
    }
    numbers
}

fn read_waiting(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> (Vec<String>, Option<String>) {
    open_review_picker(window, cx);
    let numbers = waiting_numbers(window);
    let status = label_of(window, WAITING_STATUS);
    close_review_picker(window, cx);
    (numbers, status)
}

fn settled_with(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window, &mut gpui_kit::App) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window, cx)
            })
            .expect("render the Proofread window");
        if reached {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

fn settle_until_waiting(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&[String], Option<&str>) -> bool,
) {
    let mut last = (Vec::new(), None);
    let reached = settled_with(cx, handle, |window, cx| {
        last = read_waiting(window, cx);
        done(&last.0, last.1.as_deref())
    });
    let (numbers, status) = last;
    assert!(
        reached,
        "the review picker did not list what was expected; it listed {numbers:?} and said {status:?}"
    );
}

fn settle_until_refresh_says(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    let mut last = None;
    let reached = settled_with(cx, handle, |window, cx| {
        last = support::command_label(window, cx, "Refresh what is waiting", "refresh-waiting");
        last.as_deref().is_some_and(|label| label.contains(words))
    });
    assert!(
        reached,
        "the palette's command said {last:?}, not {words:?}"
    );
}

fn two_waiting() -> Vec<Waiting> {
    vec![
        Waiting {
            number: 12,
            title: "Add the pull request reader",
            author: "ada",
        },
        Waiting {
            number: 13,
            title: "Carry a mark across a rename",
            author: "grace",
        },
    ]
}

fn waiting_environment() -> (GitHub, Environment) {
    let github = GitHub::serving([pull_request()]).with_waiting("octo", "proofread", two_waiting());
    let environment = Environment::new(github.url());
    (github, environment)
}

const GITHUB_REMOTE: &str = "https://github.com/octo/proofread.git";

#[gpui_kit::test]
fn the_pull_requests_waiting_for_the_reviewer_are_listed_and_one_opens_as_a_review(
    cx: &mut TestAppContext,
) {
    let (github, environment) = waiting_environment();
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository =
        repository_with_remote(Some("https://user:secret@github.com/octo/proofread.git"));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |numbers, _| {
        numbers.iter().any(|number| number == "13")
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-review-switch").label(),
            Some("Reviews · 2 need you")
        );
        open_review_picker(window, cx);
        assert_eq!(waiting_numbers(window), ["12", "13"]);
        assert_eq!(
            window.find("proofread-waiting-choice/12").label(),
            Some("#12 Add the pull request reader · Requested · ada")
        );
        assert_eq!(
            window.find("proofread-waiting-choice/13").label(),
            Some("#13 Carry a mark across a rename · Requested · grace")
        );
        for id in [
            "proofread-review-start/pull-request",
            "proofread-review-start/branches",
        ] {
            assert!(
                window.try_find(id).is_some(),
                "{id} is in the review picker"
            );
        }
        window.click("proofread-waiting-choice/12", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the pull request reader")
        );
    })
    .unwrap();

    let received = github.received();
    assert!(
        received
            .iter()
            .any(|request| request.target == "/repos/octo/proofread/pulls/12"),
        "the pull request was read over the API, with no clone: {received:?}"
    );
    let search: Vec<_> = received
        .iter()
        .filter(|request| request.target.starts_with("/search/issues"))
        .collect();
    assert!(!search.is_empty(), "the host asked GitHub: {received:?}");
    for request in &search {
        assert_eq!(
            request.authorization.as_deref(),
            Some(format!("Bearer {TOKEN}").as_str()),
            "the host made the request with the account's credential"
        );
        assert!(
            request.target.contains("repo%3Aocto%2Fproofread"),
            "the repository, as a web address would name it: {}",
            request.target
        );
    }
    assert!(
        received.iter().all(|request| {
            let sent = format!(
                "{} {}",
                request.target,
                request.body.clone().unwrap_or_default()
            );
            !sent.contains("secret") && !sent.contains("user:")
        }),
        "a credential in a remote is never sent: {received:?}"
    );
}

#[gpui_kit::test]
fn the_review_picker_lists_nothing_when_none_waits_or_the_repository_has_no_forge_remote(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).with_waiting("octo", "proofread", vec![]);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    let searched = || {
        github
            .received()
            .iter()
            .filter(|request| request.target.starts_with("/search/issues"))
            .count()
    };
    settle_until_waiting(cx, handle, |numbers, status| {
        searched() > 0 && numbers.is_empty() && status.is_none()
    });
    let asked = searched();

    for remote in [None, Some("https://example.org/octo/proofread.git")] {
        let repository = repository_with_remote(remote);
        open_repository_in(cx, handle, &repository);
        settle_until_refresh_says(cx, handle, "This repository has no remote on a forge.");
        cx.update_window(handle, |_, window, cx| {
            let (numbers, status) = read_waiting(window, cx);
            assert!(
                numbers.is_empty() && status.is_none(),
                "the picker has no row for a repository with no forge remote: {numbers:?} {status:?}"
            );
        })
        .unwrap();
    }
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.target.starts_with("/search/issues")),
        "nothing but the list was asked for: {:?}",
        github.received()
    );
    assert_eq!(
        searched(),
        asked,
        "a repository with no forge remote asks nobody: {:?}",
        github.received()
    );
}

#[gpui_kit::test]
fn without_an_account_the_review_picker_says_so_and_connecting_one_lists_what_waits(
    cx: &mut TestAppContext,
) {
    let (github, environment) = waiting_environment();
    let (handle, _view) = open(cx, &environment);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |_, status| {
        status == Some("Connect a GitHub account to see the pull requests waiting for you…")
    });
    cx.update_window(handle, |_, window, cx| {
        open_review_picker(window, cx);
        assert!(
            waiting_numbers(window).is_empty(),
            "a list that could not be read lists nothing"
        );
        window.click(WAITING_STATUS, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("proofread-account-token").is_some());
        window.input(TOKEN, cx);
        window.render_frame(cx);
        window.click("proofread-account-connect", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until_waiting(cx, handle, |numbers, status| {
        numbers.iter().any(|number| number == "12") && status.is_none()
    });
    assert!(
        github
            .received()
            .iter()
            .all(|request| !request.target.contains("/pulls/")),
        "connecting an account does not open a pull request: {:?}",
        github.received()
    );
}

#[gpui_kit::test]
fn a_list_that_could_not_be_read_says_why_and_can_be_read_again(cx: &mut TestAppContext) {
    let (github, environment) = waiting_environment();
    github.fail_waiting(Some(500));
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |_, status| {
        status
            == Some(
                "Could not read the pull requests waiting for your review: GitHub answered with an error (HTTP 500). Try again",
            )
    });
    github.fail_waiting(None);
    cx.update_window(handle, |_, window, cx| {
        open_review_picker(window, cx);
        window.click(WAITING_STATUS, cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until_waiting(cx, handle, |numbers, status| {
        numbers.iter().any(|number| number == "12") && status.is_none()
    });
}

#[gpui_kit::test]
fn an_answer_that_breaks_the_contract_is_refused_with_a_reason_the_reviewer_sees(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).with_waiting(
        "octo",
        "proofread",
        vec![Waiting {
            number: 0,
            title: "Not a pull request number",
            author: "ada",
        }],
    );
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |_, status| {
        status.is_some_and(|status| {
            status.contains(
                "The forge answer was refused: waiting review 0 number must be a whole number of at least 1",
            )
        })
    });
    cx.update_window(handle, |_, window, cx| {
        let (numbers, status) = read_waiting(window, cx);
        let status = status.unwrap_or_default();
        assert!(
            status.starts_with("Could not read the pull requests waiting for your review:")
                && status.ends_with("Try again"),
            "the row offers to read the list again: {status}"
        );
        assert!(
            numbers.is_empty(),
            "nothing of the refused answer is listed: {numbers:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_provider_that_does_not_declare_list_adds_nothing_to_the_review_picker(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url())
        .with_github_operations("[\"open\", \"threads\", \"reply\", \"revisions\"]");
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_refresh_says(
        cx,
        handle,
        "GitHub does not list the pull requests waiting for your review.",
    );
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/heads/main")
                .is_some(),
            "the sidebar is still shown"
        );
        open_review_picker(window, cx);
        assert!(
            waiting_numbers(window).is_empty() && window.try_find(WAITING_STATUS).is_none(),
            "the picker has no row about a list the provider does not give"
        );
        for id in [
            "proofread-review-start/pull-request",
            "proofread-review-start/branches",
        ] {
            assert!(
                window.try_find(id).is_some(),
                "{id} is still in the review picker"
            );
        }
        close_review_picker(window, cx);
    })
    .unwrap();
    assert!(
        github.received().is_empty(),
        "a provider that did not declare `list` is never asked: {:?}",
        github.received()
    );
}

fn look_for_branch_pull(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    view: &Entity<proofread::Proofread>,
    branch: &str,
) -> proofread_extensions::ForgeBranchPull {
    let started = cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, cx| {
            host.request_forge_branch_pull(
                "github",
                "https://github.com/octo/proofread",
                branch,
                cx,
            )
        })
    });
    assert!(started, "GitHub declares `pull`, so it is asked");
    let mut last = None;
    let reached = settled_with(cx, handle, |_, cx| {
        let read = view.read(cx).extensions().read(cx).forge_branch_pull();
        last = read.map(|read| read.state().clone());
        !matches!(
            last,
            None | Some(proofread_extensions::ForgeBranchPull::Loading)
        )
    });
    assert!(reached, "the look did not finish: {last:?}");
    last.expect("a look")
}

#[gpui_kit::test]
fn the_pull_request_of_a_branch_is_found_by_its_head(cx: &mut TestAppContext) {
    let mut pull = pull_request();
    pull.head_ref = "topic";
    let github = GitHub::serving([pull]);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);

    let found = look_for_branch_pull(cx, handle, &view, "topic");
    let proofread_extensions::ForgeBranchPull::Loaded(found) = found else {
        panic!("not loaded: {found:?}");
    };
    let pull = found.pull().expect("topic is the head of #12");
    assert_eq!(pull.number(), 12);
    assert_eq!(pull.url(), "https://github.com/octo/proofread/pull/12");
    assert_eq!(pull.title(), "Add the pull request reader");

    let none = look_for_branch_pull(cx, handle, &view, "unrelated");
    let proofread_extensions::ForgeBranchPull::Loaded(none) = none else {
        panic!("not loaded: {none:?}");
    };
    assert_eq!(none.pull(), None);
}

#[gpui_kit::test]
fn a_pull_request_whose_head_is_in_another_repository_of_the_owner_is_not_offered(
    cx: &mut TestAppContext,
) {
    let mut pull = pull_request();
    pull.head_ref = "topic";
    // `head=octo:topic` matches it, but its head is in octo/elsewhere.
    let github =
        GitHub::serving([pull]).with_head_repository("octo", "proofread", 12, "octo/elsewhere");
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);

    let answer = look_for_branch_pull(cx, handle, &view, "topic");
    let proofread_extensions::ForgeBranchPull::Loaded(answer) = answer else {
        panic!("not loaded: {answer:?}");
    };
    assert_eq!(answer.pull(), None, "another repository's branch");
}

#[gpui_kit::test]
fn a_branch_named_like_an_attack_is_one_encoded_value_under_the_pulls_path(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    github.clear_received();

    let branch = "x/../../user?#@evil";
    let answer = look_for_branch_pull(cx, handle, &view, branch);
    assert!(
        matches!(&answer, proofread_extensions::ForgeBranchPull::Loaded(found) if found.pull().is_none()),
        "the host's fetch rules accept the request, and nothing has that head: {answer:?}"
    );
    let targets: Vec<String> = github
        .received()
        .into_iter()
        .map(|request| request.target)
        .collect();
    assert_eq!(
        targets,
        [
            "/repos/octo/proofread/pulls?state=open&head=octo%3Ax%2F..%2F..%2Fuser%3F%23%40evil&per_page=30"
        ],
        "one read, under the repository's pulls, with the branch encoded as a value"
    );
}

#[gpui_kit::test]
fn the_list_is_read_on_request_from_the_palette(cx: &mut TestAppContext) {
    let (github, environment) = waiting_environment();
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |numbers, _| numbers == ["12", "13"]);

    let mut waiting = two_waiting();
    waiting.push(Waiting {
        number: 14,
        title: "Name the new control",
        author: "mira",
    });
    github.set_waiting("octo", "proofread", waiting);
    support::run_command_via(cx, handle, "Refresh what is waiting");
    settle_until_waiting(cx, handle, |numbers, _| numbers == ["12", "13", "14"]);

    github.set_waiting("octo", "proofread", two_waiting());
    support::run_command_via(cx, handle, "Refresh what is waiting");
    settle_until_waiting(cx, handle, |numbers, _| numbers == ["12", "13"]);
}

#[gpui_kit::test]
fn the_list_is_read_again_when_the_window_is_activated(cx: &mut TestAppContext) {
    let (github, environment) = waiting_environment();
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |numbers, _| {
        numbers.iter().any(|number| number == "13")
    });
    github.set_waiting("octo", "proofread", vec![]);
    cx.update_window(handle, |_, window, _| window.activate_window())
        .unwrap();
    settle_until_waiting(cx, handle, |numbers, status| {
        numbers.is_empty() && status.is_none()
    });
}

#[gpui_kit::test]
fn a_slow_list_never_blocks_the_window_and_is_dropped_when_the_repository_changed(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()])
        .with_waiting("octo", "proofread", two_waiting())
        .with_waiting(
            "octo",
            "other",
            vec![Waiting {
                number: 77,
                title: "Something in the other repository",
                author: "ada",
            }],
        );
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |numbers, _| {
        numbers.iter().any(|number| number == "13")
    });

    github.delay_waiting("octo", "proofread", std::time::Duration::from_millis(1500));
    let other = repository_with_remote(Some("https://github.com/octo/other.git"));
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Refresh what is waiting");
        window.render_frame(cx);
        let (numbers, status) = read_waiting(window, cx);
        assert_eq!(
            status.as_deref(),
            Some("Reading the pull requests waiting for your review…")
        );
        assert!(numbers.is_empty(), "{numbers:?}");
        window.click("proofread-sidebar-ref/refs/heads/main", cx);
        window.render_frame(cx);
        assert!(support::is_inspecting(window, "refs/heads/main"));
        open_repository(window, cx, other.path());
    })
    .unwrap();
    settle_until_waiting(cx, handle, |numbers, _| {
        numbers.iter().any(|number| number == "77")
    });
    std::thread::sleep(std::time::Duration::from_millis(1800));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let (numbers, _) = read_waiting(window, cx);
        assert_eq!(
            numbers,
            ["77"],
            "the answer for the repository that was left is dropped"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_pull_request_with_a_review_in_progress_is_listed_once(cx: &mut TestAppContext) {
    let (_github, environment) = waiting_environment();
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |numbers, _| {
        numbers.iter().any(|number| number == "12")
    });
    cx.update_window(handle, |_, window, cx| {
        open_review_picker(window, cx);
        window.click("proofread-waiting-choice/12", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-file-name-filter").is_some()
    });
    press(cx, handle, "r");
    support::run_command_via(cx, handle, "Back to the repository");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/main")
            .is_some()
    });
    settle_until_waiting(cx, handle, |numbers, _| {
        numbers.iter().any(|number| number == "13")
    });
    cx.update_window(handle, |_, window, cx| {
        open_review_picker(window, cx);
        assert_eq!(
            waiting_numbers(window),
            ["13"],
            "#12 is a review in progress, not listed twice"
        );
        let rows = window
            .within("proofread-picker")
            .find_all_by_role(Role::Button)
            .into_iter()
            .filter_map(|row| row.label().map(str::to_owned))
            .filter(|label| label.contains("Add the pull request reader"))
            .count();
        assert_eq!(rows, 1, "one row says #12");
        close_review_picker(window, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_pull_request_picker_offers_what_waits_and_still_takes_a_typed_address(
    cx: &mut TestAppContext,
) {
    let unlisted = PullRequest {
        number: 20,
        title: "Not waiting for the reviewer",
        ..pull_request()
    };
    let github = GitHub::serving([pull_request(), unlisted]).with_waiting(
        "octo",
        "proofread",
        two_waiting(),
    );
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    let repository = repository_with_remote(Some(GITHUB_REMOTE));
    open_repository_in(cx, handle, &repository);
    settle_until_waiting(cx, handle, |numbers, _| {
        numbers.iter().any(|number| number == "13")
    });

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Review pull request");
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-waiting-choice/12").label(),
            Some("#12 Add the pull request reader · ada")
        );
        assert!(window.try_find("proofread-waiting-choice/13").is_some());
        window.click("proofread-waiting-choice/12", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the pull request reader")
        );
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, "https://github.com/octo/proofread/pull/20")
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-review-title")
            .is_some_and(|title| title.label() == Some("Not waiting for the reviewer"))
    });
}

#[path = "github_pull_request/thread_states.rs"]
mod thread_states;
#[path = "github_pull_request/turned_off.rs"]
mod turned_off;

mod threads_in_place {
    use super::*;

    fn long_thread() -> Discussion {
        let comment =
            |id: u64, reply: Option<u64>, author: &'static str, body: &'static str| ReviewComment {
                id,
                in_reply_to: reply,
                path: "src/lib.rs",
                line: Some(2),
                original_line: 2,
                side: "RIGHT",
                commit: HEAD_SHA,
                original_commit: HEAD_SHA,
                subject: "line",
                author,
                body,
                created_at: "2026-01-02T03:04:05Z",
            };
        Discussion {
            review_comments: vec![
                comment(1001, None, "grace", "First words."),
                comment(1002, Some(1001), "ada", "Second words."),
                comment(1003, Some(1001), "linus", "Third words."),
                comment(1004, Some(1001), "ada", "Fourth words."),
                comment(1005, Some(1001), "grace", "Fifth words."),
            ],
            ..Discussion::default()
        }
    }

    #[gpui_kit::test]
    fn a_finding_and_a_thread_have_the_same_edges_and_the_same_heading(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]).with_discussion(
            "octo",
            "proofread",
            12,
            long_thread(),
        );
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        cx.update_window(handle, |_, window, cx| {
            open_pull_request(window, cx, PR_URL)
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-thread/github/1001").is_some()
        });
        support::write_finding_on(cx, handle, 1);
        cx.update_window(handle, |_, window, cx| {
            window.input("A private note.", cx);
            window.press("secondary-enter", cx);
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-finding/finding-1").is_some()
                && window.try_find("proofread-thread/github/1001").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            let finding = window.find("proofread-finding/finding-1").bounds();
            let thread = window.find("proofread-thread/github/1001").bounds();
            assert_eq!(finding.left(), thread.left());
            assert_eq!(finding.size.width, thread.size.width);
            // The words of a heading are centred in it, so their middle is as
            // far under the card's edge in both.
            let middle = |id: &str, card: gpui_kit::Bounds<gpui_kit::Pixels>| {
                window.find(id.to_owned()).bounds().center().y - card.top()
            };
            let (of_finding, of_thread) = (
                middle("proofread-finding-whose/finding-1", finding),
                middle("proofread-thread-heading/github/1001", thread),
            );
            assert!(
                (of_finding - of_thread).abs() <= gpui_kit::px(1.),
                "the headings are as high: {of_finding:?} and {of_thread:?}"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_long_thread_is_folded_to_its_first_and_last_comments_and_can_be_opened(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([pull_request()]).with_discussion(
            "octo",
            "proofread",
            12,
            long_thread(),
        );
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        cx.update_window(handle, |_, window, cx| {
            open_pull_request(window, cx, PR_URL)
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-thread/github/1001").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-thread-heading/github/1001").as_deref(),
                Some("Thread on GitHub · 5 comments")
            );
            assert!(
                window
                    .try_find("proofread-thread-comment/github/1001/1001")
                    .is_some()
            );
            assert!(
                window
                    .try_find("proofread-thread-comment/github/1001/1005")
                    .is_some()
            );
            assert!(
                window
                    .try_find("proofread-thread-comment/github/1001/1003")
                    .is_none(),
                "the comments between are not shown in full"
            );
            let line = label_of(window, "proofread-thread-comment-line/github/1001/1003").unwrap();
            assert!(
                line.contains("Third words."),
                "but on one line each: {line}"
            );
            assert_eq!(
                window.find("proofread-thread-fold/github/1001").label(),
                Some("Show the 3 comments between the first and the last in full")
            );
        })
        .unwrap();
        click_by_id(cx, handle, "proofread-thread-fold/github/1001");
        cx.update_window(handle, |_, window, _| {
            for comment in 1001..=1005 {
                assert!(
                    window
                        .try_find(format!("proofread-thread-comment/github/1001/{comment}"))
                        .is_some(),
                    "{comment}"
                );
            }
            assert_eq!(
                window.find("proofread-thread-fold/github/1001").label(),
                Some("Show the comments between the first and the last on one line each")
            );
        })
        .unwrap();
        click_by_id(cx, handle, "proofread-thread-fold/github/1001");
        cx.update_window(handle, |_, window, _| {
            assert!(
                window
                    .try_find("proofread-thread-comment/github/1001/1003")
                    .is_none()
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_thread_in_a_reviewed_file_is_counted_on_its_header_and_t_opens_the_file_keeping_the_mark(
        cx: &mut TestAppContext,
    ) {
        let (_github, _environment, handle, _view) = open_with_discussion(cx);
        settle_until(cx, handle, |window| {
            window.try_find("proofread-thread/github/1001").is_some()
                && window.try_find("proofread-file-name-filter").is_some()
        });
        press(cx, handle, "]");
        press(cx, handle, "r");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-file-threads/src/lib.rs")
                .is_some()
        });
        let coverage = cx
            .update_window(handle, |_, window, _| {
                assert!(
                    window.try_find("proofread-thread/github/1001").is_none(),
                    "a collapsed file draws no cards"
                );
                assert_eq!(
                    label_of(window, "proofread-file-threads/src/lib.rs").as_deref(),
                    Some("1 thread in this file, folded away with it")
                );
                label_of(window, "proofread-files-coverage").unwrap()
            })
            .unwrap();
        press(cx, handle, "t");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-thread/github/1001")
                .is_some_and(|card| card.visible())
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-files-coverage").as_deref(),
                Some(coverage.as_str()),
                "reading a thread marks nothing and unmarks nothing"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_thread_in_a_generated_file_is_counted_on_its_header_and_t_opens_the_file(
        cx: &mut TestAppContext,
    ) {
        let mut pull = pull_request();
        pull.files[0].path = "Cargo.lock";
        let mut threads = long_thread();
        for comment in &mut threads.review_comments {
            comment.path = "Cargo.lock";
        }
        let github = GitHub::serving([pull]).with_discussion("octo", "proofread", 12, threads);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        cx.update_window(handle, |_, window, cx| {
            open_pull_request(window, cx, PR_URL)
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-file-threads/Cargo.lock")
                .is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-file-generated/Cargo.lock").as_deref(),
                Some("Generated file")
            );
            assert_eq!(
                label_of(window, "proofread-file-threads/Cargo.lock").as_deref(),
                Some("1 thread in this file, folded away with it")
            );
            assert!(window.try_find("proofread-thread/github/1001").is_none());
        })
        .unwrap();
        press(cx, handle, "t");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-thread/github/1001")
                .is_some_and(|card| card.visible())
        });
    }

    #[gpui_kit::test]
    fn a_thread_with_no_place_in_the_diff_is_read_and_replied_to_in_the_threads_tab(
        cx: &mut TestAppContext,
    ) {
        let (github, _environment, handle, _view) = reviewer_with_account(cx);
        open_threads_tab(cx, handle);
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-thread-row/github/1004")
                .is_some()
        });
        click_by_id(cx, handle, "proofread-thread-row/github/1004");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-outdated-thread-reply/github/1004")
                .is_some()
        });
        cx.update_window(handle, |_, window, _| {
            let card = label_of(window, "proofread-outdated-thread/github/1004").unwrap();
            assert!(
                card.contains("made on revision 1234567")
                    && card.contains("This old helper is wrong."),
                "the tab says what it was written on: {card}"
            );
        })
        .unwrap();
        click_by_id(cx, handle, "proofread-outdated-thread-reply/github/1004");
        type_text(cx, handle, REPLY);
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-reply-confirmation").is_some()
        });
        press(cx, handle, "secondary-shift-enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-reply-editor").is_none()
                && label_of(window, "proofread-outdated-thread/github/1004")
                    .unwrap_or_default()
                    .contains("Reply sent to GitHub")
        });
        let writes = github.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert_eq!(
            writes[0].target,
            "/repos/octo/proofread/pulls/12/comments/1004/replies"
        );
    }

    #[gpui_kit::test]
    fn the_confirmation_takes_the_send_chord_and_the_finish_panel_sends_no_review(
        cx: &mut TestAppContext,
    ) {
        let (github, _environment, handle, _view) = reviewer_with_account(cx);
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1900.), gpui_kit::px(1000.)),
        );
        click_by_id(cx, handle, "proofread-finish-review");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-finish").is_some()
        });
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        confirmation_for(cx, handle, REPLY);
        click_by_id(cx, handle, "proofread-reply-confirm-text");
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        press(cx, handle, "secondary-shift-enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-reply-editor").is_none()
        });
        let writes = github.writes();
        assert_eq!(writes.len(), 1, "one request: {writes:?}");
        assert_eq!(writes[0].target, THREAD_PATH, "the reply, and no review");
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-finish").is_some(),
                "the panel stays open: nothing was sent from it"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn choosing_a_thread_in_the_tab_goes_to_it_in_the_diff(cx: &mut TestAppContext) {
        let (_github, _environment, handle, _view) = open_with_discussion(cx);
        settle_until(cx, handle, |window| {
            window.try_find("proofread-thread/github/1001").is_some()
        });
        open_threads_tab(cx, handle);
        click_by_id(cx, handle, "proofread-thread-row/github/1003");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-thread/github/1003")
                .is_some_and(|card| card.visible())
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                label_of(window, "proofread-thread/github/1003")
                    .unwrap()
                    .contains("Selected thread"),
                "the thread chosen in the tab is the selected one"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn t_is_a_letter_in_the_reply_field(cx: &mut TestAppContext) {
        let (_github, _environment, handle, _view) = reviewer_with_account(cx);
        start_reply(cx, handle, "t at the start, then t t");
        cx.update_window(handle, |_, window, _| {
            let field = window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .find(|input| input.label() == Some("Reply text"))
                .expect("the reply's text field");
            assert_eq!(field.value(), Some("t at the start, then t t"));
            assert!(
                window.try_find("proofread-thread-notice").is_none(),
                "typing `t` did not step to a thread"
            );
        })
        .unwrap();
    }

    fn slide_in(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        for _ in 0..4 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(100));
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
    }

    fn narrow_threads(cx: &mut TestAppContext, base_font: f32) {
        let (github, _environment, handle, _view) = reviewer_with_account(cx);
        cx.update(|cx| {
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.font_size = gpui_kit::px(base_font)
            })
        });
        let minimum = cx.update(|cx| proofread::min_window_size(cx));
        cx.simulate_window_resize(handle, minimum);
        slide_in(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-list-column").is_none());
            let count = support::list_tab(window, 2);
            assert!(
                count.starts_with("Threads · "),
                "the count is on the tab: {count}"
            );
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| support::show_threads(window, cx))
            .unwrap();
        slide_in(cx, handle);
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-thread-row/github/1004")
                .is_some()
        });
        click_by_id(cx, handle, "proofread-thread-row/github/1004");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-outdated-thread-reply/github/1004")
                .is_some()
        });
        cx.update_window(handle, |_, window, _| {
            let viewport = window.viewport_size();
            for id in [
                "proofread-thread-row/github/1001",
                "proofread-outdated-thread/github/1004",
                "proofread-outdated-thread-reply/github/1004",
            ] {
                let bounds = window.find(id).bounds();
                assert!(
                    bounds.left() >= gpui_kit::px(-1.)
                        && bounds.right() <= viewport.width + gpui_kit::px(1.)
                        && bounds.size.width > gpui_kit::px(50.),
                    "at {base_font}px {id} is on screen: {bounds:?} in {viewport:?}"
                );
            }
        })
        .unwrap();
        click_by_id(cx, handle, "proofread-outdated-thread-reply/github/1004");
        type_text(cx, handle, REPLY);
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-reply-confirmation").is_some()
        });
        // The confirmation is taller than the window leaves: its buttons are
        // reached by scrolling the list, as a reviewer does with the wheel.
        for _ in 0..12 {
            let reached = cx
                .update_window(handle, |_, window, _| {
                    let viewport = window.viewport_size();
                    ["proofread-reply-post", "proofread-reply-back"]
                        .iter()
                        .all(|id| {
                            let bounds = window.find(*id).bounds();
                            window.find(*id).visible() && bounds.bottom() <= viewport.height
                        })
                })
                .unwrap();
            if reached {
                break;
            }
            cx.update_window(handle, |_, window, cx| {
                window.scroll(
                    "proofread-list-column",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(-120.),
                    )),
                    cx,
                );
                window.render_frame(cx);
            })
            .unwrap();
        }
        cx.update_window(handle, |_, window, _| {
            let viewport = window.viewport_size();
            for id in [
                "proofread-reply-confirmation",
                "proofread-reply-post",
                "proofread-reply-back",
            ] {
                let bounds = window.find(id).bounds();
                assert!(
                    bounds.left() >= gpui_kit::px(-1.)
                        && bounds.right() <= viewport.width + gpui_kit::px(1.),
                    "at {base_font}px {id} is inside the window's width: {bounds:?} in {viewport:?}"
                );
            }
            for id in ["proofread-reply-post", "proofread-reply-back"] {
                assert!(
                    window.find(id).visible()
                        && window.find(id).bounds().bottom() <= viewport.height,
                    "at {base_font}px {id} can be reached by scrolling"
                );
            }
            assert_eq!(
                label_of(window, "proofread-reply-confirm-text").as_deref(),
                Some(REPLY)
            );
        })
        .unwrap();
        assert!(
            github.writes().is_empty(),
            "nothing is sent before the reviewer confirms"
        );
        press(cx, handle, "secondary-shift-enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-reply-editor").is_none()
                && label_of(window, "proofread-outdated-thread/github/1004")
                    .unwrap_or_default()
                    .contains("Reply sent to GitHub")
        });
        let writes = github.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert_eq!(
            writes[0].target,
            "/repos/octo/proofread/pulls/12/comments/1004/replies"
        );
        for _ in 0..12 {
            let seen = cx
                .update_window(handle, |_, window, _| {
                    let heading = window.find("proofread-threads-heading").bounds();
                    window
                        .try_find("proofread-thread-row/github/1001")
                        .is_some_and(|row| row.visible() && row.bounds().top() >= heading.bottom())
                })
                .unwrap();
            if seen {
                break;
            }
            cx.update_window(handle, |_, window, cx| {
                window.scroll(
                    "proofread-list-column",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(240.),
                    )),
                    cx,
                );
                window.render_frame(cx);
            })
            .unwrap();
        }
        click_by_id(cx, handle, "proofread-thread-row/github/1001");
        slide_in(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window
                    .try_find("proofread-thread-row/github/1001")
                    .is_none(),
                "the list is closed"
            );
            assert_eq!(window.find("proofread-main-area").focused(), Some(true));
            assert!(window.find("proofread-thread/github/1001").visible());
        })
        .unwrap();
        press(cx, handle, "t");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-list-column").is_none());
            assert!(window.try_find("proofread-thread-notice").is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_threads_list_over_the_diff_replies_in_place_at_the_minimum_window(
        cx: &mut TestAppContext,
    ) {
        narrow_threads(cx, 15.);
    }

    #[gpui_kit::test]
    fn the_threads_list_over_the_diff_replies_in_place_at_the_minimum_window_zoomed(
        cx: &mut TestAppContext,
    ) {
        narrow_threads(cx, 20.);
    }
}

mod by_eye {
    use super::*;
    use gpui_kit::test::TestEventExt as _;

    #[gpui_kit::test]
    fn the_header_names_the_pull_request_the_way_a_person_does(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        cx.update_window(handle, |_, window, cx| {
            open_pull_request(window, cx, PR_URL)
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-review-title").is_some()
        });
        let width_of_title = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.find("proofread-review-title").bounds().size.width
            })
            .unwrap()
        };
        let at_default = width_of_title(cx);

        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-review-title").label(),
                Some("Add the pull request reader")
            );
            assert_eq!(
                label_of(window, "proofread-review-detail").as_deref(),
                Some("#12 · pr-reader into main · at 9f8e7d6")
            );
            for gone in [
                "proofread-review-id",
                "proofread-review-context",
                "proofread-review-revision/base",
                "proofread-review-revision/head",
                "proofread-review-revision/merge-base",
            ] {
                assert!(
                    window.try_find(gone).is_none(),
                    "{gone} is not in the header"
                );
            }
        })
        .unwrap();

        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(3000.), gpui_kit::px(1200.)),
        );
        let roomy = width_of_title(cx);
        assert_eq!(
            at_default, roomy,
            "the title is whole at the default window"
        );

        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-list-more", cx);
            window.render_frame(cx);
            window.within("popup-menu").click(0usize, cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                label_of(window, "proofread-review-revision/head").as_deref(),
                Some(format!("Head pr-reader · {HEAD_SHA}").as_str())
            );
            assert_eq!(
                label_of(window, "proofread-review-revision/base").as_deref(),
                Some(format!("Base main · {BASE_SHA}").as_str())
            );
            assert_eq!(
                label_of(window, "proofread-review-id").as_deref(),
                Some("forge/github/review/octo/proofread#12")
            );
        })
        .unwrap();

        press(cx, handle, "s");
        cx.update_window(handle, |_, window, _| {
            let account = label_of(window, "proofread-finish-account").expect("the account line");
            assert!(account.contains("octo/proofread#12"), "{account}");
            assert!(!account.contains("forge/github"), "{account}");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_commit_has_no_finding_button_after_going_back_from_a_pull_request(
        cx: &mut TestAppContext,
    ) {
        let (_github, environment) = waiting_environment();
        let (handle, view) = open(cx, &environment);
        connect_account(cx, &view, TOKEN);
        let repository = repository_with_remote(Some(GITHUB_REMOTE));
        open_repository_in(cx, handle, &repository);
        settle_until_waiting(cx, handle, |numbers, _| {
            numbers.iter().any(|number| number == "12")
        });
        cx.update_window(handle, |_, window, cx| {
            open_review_picker(window, cx);
            window.click("proofread-waiting-choice/12", cx);
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-write-finding").is_some()
        });
        support::run_command_via(cx, handle, "Back to the repository");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-sidebar-ref/refs/heads/main")
                .is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            let first = window
                .find_all_by_role(Role::ListItem)
                .into_iter()
                .next()
                .expect("a commit row");
            let center = first.bounds().center();
            window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
            window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-commit-subject").is_some()
                && window.try_find("proofread-file-indicator").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-write-finding").is_none(),
                "a commit has no Finding button, whatever was read before it"
            );
        })
        .unwrap();
    }
}

mod commit_menu {
    use super::*;

    const REMOTE: &str = "https://github.com/octo/proofread.git";

    struct Fixture {
        dir: tempfile::TempDir,
        root: git2::Oid,
        topic_tip: git2::Oid,
    }

    /// `main` with one commit, `topic` on top of it with one more (checked
    /// out), and an `origin` on GitHub.
    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("a temporary repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        let mut when = 1_709_543_520;
        let mut commit = |reference: &str, parent: Option<git2::Oid>, file: &str, subject: &str| {
            when += 600;
            let signature =
                git2::Signature::new("Ada Lovelace", "ada@example.com", &git2::Time::new(when, 0))
                    .expect("a signature");
            let mut builder = repository.treebuilder(None).expect("a tree builder");
            let blob = repository.blob(subject.as_bytes()).expect("a blob");
            builder.insert(file, blob, 0o100644).expect("an entry");
            let tree = repository
                .find_tree(builder.write().expect("a tree"))
                .expect("the tree");
            let parent = parent.map(|oid| repository.find_commit(oid).expect("a parent"));
            repository
                .commit(
                    Some(reference),
                    &signature,
                    &signature,
                    subject,
                    &tree,
                    &parent.iter().collect::<Vec<_>>(),
                )
                .expect("a commit")
        };
        let root = commit("refs/heads/main", None, "base.txt", "Open the workspace");
        let topic_tip = commit("refs/heads/topic", Some(root), "t1.txt", "Topic one");
        repository.set_head("refs/heads/topic").expect("check out");
        repository.remote("origin", REMOTE).expect("a remote");
        drop(repository);
        Fixture {
            dir,
            root,
            topic_tip,
        }
    }

    fn on_topic() -> PullRequest {
        PullRequest {
            head_ref: "topic",
            ..pull_request()
        }
    }

    fn open_commit(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) -> String {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            support::run_command(window, cx, "switch repository");
            window.render_frame(cx);
            support::click_picker_input(window, cx);
            window.input(fixture.dir.path().to_string_lossy().as_ref(), cx);
            window.click("proofread-repository-open", cx);
        })
        .expect("open the repository");
        let row = format!(
            "proofread-commit-row/{}",
            proofread_git::commit_comparison_id(&fixture.topic_tip.to_string())
        );
        settle_until(cx, handle, |window| window.try_find(row.clone()).is_some());
        cx.update_window(handle, |_, window, cx| window.click(row.clone(), cx))
            .expect("click the commit");
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-commit-subject").as_deref() == Some("Topic one")
        });
        row
    }

    fn menu_ids(window: &gpui_kit::Window) -> Vec<String> {
        window
            .elements()
            .iter()
            .filter_map(|element| match element.path().last() {
                Some(gpui_kit::ElementId::Name(name))
                    if name.starts_with("proofread-review-preset/") =>
                {
                    Some(name.to_string())
                }
                _ => None,
            })
            .collect()
    }

    fn asked_for_pulls(github: &GitHub) -> bool {
        github
            .received()
            .iter()
            .any(|request| request.target.contains("pulls?"))
    }

    #[gpui_kit::test]
    fn a_commit_on_a_branch_with_a_pull_request_offers_it_in_its_slot_of_the_open_menu(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([on_topic()]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        let fixture = fixture();
        open_commit(cx, handle, &fixture);

        cx.update_window(handle, |_, window, cx| {
            support::open_main_choices(window, cx, "proofread-review-menu");
            window.render_frame(cx);
        })
        .expect("open the Review menu");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-review-preset/pull").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                menu_ids(window),
                [
                    "proofread-review-preset/branch",
                    "proofread-review-preset/pull",
                    "proofread-review-preset/commit"
                ],
                "the pull request follows the branch's own review, in its slot"
            );
            assert_eq!(
                label_of(window, "proofread-review-preset/pull").as_deref(),
                Some("#12 Add the pull request reader"),
            );
            assert!(menu_ids(window).contains(&"proofread-review-preset/commit".to_owned()));
            assert!(!visible_label(window, "Looking for a pull request…"));
            assert_eq!(
                label_of(window, "proofread-review-count/pull").as_deref(),
                Some("on GitHub"),
                "the provider's name, not a fixed one"
            );
        })
        .unwrap();

        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-review-preset/pull", cx)
        })
        .expect("choose the pull request");
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-review-title").as_deref()
                == Some("Add the pull request reader")
        });
    }

    fn bounds_of(
        window: &gpui_kit::Window,
        id: &str,
    ) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
        window
            .try_find(id.to_owned())
            .map(|element| element.bounds())
    }

    fn open_menu(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| {
            support::open_main_choices(window, cx, "proofread-review-menu");
            window.render_frame(cx);
        })
        .expect("open the Review menu");
    }

    fn watch_slot_fill(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        done: impl Fn(&gpui_kit::Window) -> bool,
    ) {
        open_menu(cx, handle);
        let (above, below) = cx
            .update_window(handle, |_, window, _| {
                assert!(
                    visible_label(window, "Looking for a pull request…"),
                    "the slot is held while the forge is asked: {:?}",
                    menu_ids(window)
                );
                (
                    bounds_of(window, "proofread-review-preset/branch"),
                    bounds_of(window, "proofread-review-preset/commit"),
                )
            })
            .expect("the open menu");
        assert!(above.is_some() && below.is_some());
        settle_until(cx, handle, |window| {
            assert_eq!(
                bounds_of(window, "proofread-review-preset/branch"),
                above,
                "the item above the slot did not move"
            );
            assert_eq!(
                bounds_of(window, "proofread-review-preset/commit"),
                below,
                "the item below the slot did not move"
            );
            done(window)
        });
    }

    #[gpui_kit::test]
    fn the_pull_request_fills_its_reserved_slot_without_moving_the_items_above(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([on_topic()]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        let fixture = fixture();
        open_commit(cx, handle, &fixture);
        watch_slot_fill(cx, handle, |window| {
            window.try_find("proofread-review-preset/pull").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            let (branch, pull) = (
                bounds_of(window, "proofread-review-preset/branch").unwrap(),
                bounds_of(window, "proofread-review-preset/pull").unwrap(),
            );
            assert!(pull.origin.y > branch.origin.y, "the slot is below it");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_pull_requests_second_line_is_held_while_it_is_counted(cx: &mut TestAppContext) {
        let fixture = fixture();
        let head: &'static str = fixture.root.to_string().leak();
        let github = GitHub::serving([PullRequest {
            head_sha: head,
            ..on_topic()
        }]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        open_commit(cx, handle, &fixture);
        let note = format!("#12 is at {}; local is 1 ahead", &head[..7]);
        watch_slot_fill(cx, handle, |window| {
            label_of(window, "proofread-review-reason/pull").as_deref() == Some(note.as_str())
        });
    }

    #[gpui_kit::test]
    fn a_missing_pull_request_leaves_a_quiet_slot_in_place(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        let fixture = fixture();
        open_commit(cx, handle, &fixture);
        watch_slot_fill(cx, handle, |window| {
            visible_label(window, "No pull request for topic")
        });
    }

    #[gpui_kit::test]
    fn a_pull_request_at_the_local_tip_replaces_the_whole_branch_item(cx: &mut TestAppContext) {
        let fixture = fixture();
        let head: &'static str = fixture.topic_tip.to_string().leak();
        let github = GitHub::serving([PullRequest {
            head_sha: head,
            ..on_topic()
        }]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        open_commit(cx, handle, &fixture);
        open_menu(cx, handle);
        settle_until(cx, handle, |window| {
            window.try_find("proofread-review-preset/pull").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                menu_ids(window),
                [
                    "proofread-review-preset/pull",
                    "proofread-review-preset/commit"
                ],
                "the same diff once"
            );
        })
        .unwrap();
    }

    fn highlight_survives_the_fill(cx: &mut TestAppContext, moved: bool) {
        let github = GitHub::serving([on_topic()]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        let fixture = fixture();
        open_commit(cx, handle, &fixture);
        open_menu(cx, handle);
        if moved {
            settle_until(cx, handle, |window| {
                support::highlighted_menu_row(window).is_some()
            });
            cx.update_window(handle, |_, window, cx| window.press("down", cx))
                .expect("press down");
        }
        let mut want = String::new();
        settle_until(cx, handle, |window| {
            want = support::highlighted_menu_row(window).unwrap_or_default();
            if moved {
                !want.is_empty() && want != "proofread-review-preset/branch"
            } else {
                want == "proofread-review-preset/branch"
            }
        });
        settle_until(cx, handle, |window| {
            window.try_find("proofread-review-preset/pull").is_some()
        });
        for _ in 0..5 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                support::highlighted_menu_row(window).as_deref(),
                Some(want.as_str()),
                "the highlight stayed (moved: {moved})"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_default_highlight_stays_when_the_pull_request_fills_its_slot(cx: &mut TestAppContext) {
        highlight_survives_the_fill(cx, false);
    }

    #[gpui_kit::test]
    fn a_moved_highlight_stays_when_the_pull_request_fills_its_slot(cx: &mut TestAppContext) {
        highlight_survives_the_fill(cx, true);
    }

    #[gpui_kit::test]
    fn a_long_pull_request_title_stays_one_truncated_row(cx: &mut TestAppContext) {
        let long: &'static str = "word ".repeat(60).leak();
        let fixture = fixture();
        let head: &'static str = fixture.topic_tip.to_string().leak();
        let github = GitHub::serving([PullRequest {
            title: long,
            head_sha: head,
            ..on_topic()
        }]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        open_commit(cx, handle, &fixture);
        open_menu(cx, handle);
        settle_until(cx, handle, |window| {
            window.try_find("proofread-review-preset/pull").is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let pull = bounds_of(window, "proofread-review-preset/pull").unwrap();
            let commit = bounds_of(window, "proofread-review-preset/commit").unwrap();
            assert!(
                (pull.size.height - commit.size.height * 2.).abs() <= gpui_kit::px(1.),
                "its title on one line, and the line under it: {pull:?} beside {commit:?}"
            );
            assert!(
                f32::from(pull.size.width) < 520.0,
                "inside the menu's width: {:?}",
                pull.size.width
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_pull_request_behind_the_local_tip_says_local_is_ahead(cx: &mut TestAppContext) {
        let fixture = fixture();
        let head: &'static str = fixture.root.to_string().leak();
        let github = GitHub::serving([PullRequest {
            head_sha: head,
            ..on_topic()
        }]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        open_commit(cx, handle, &fixture);
        open_menu(cx, handle);
        let note = format!("#12 is at {}; local is 1 ahead", &head[..7]);
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-review-reason/pull").as_deref() == Some(note.as_str())
        });
    }

    fn only_local_items(cx: &mut TestAppContext, github: &GitHub) -> (AnyWindowHandle, Fixture) {
        let environment = Environment::new(github.url());
        let (handle, _view) = open(cx, &environment);
        let fixture = fixture();
        open_commit(cx, handle, &fixture);
        cx.update_window(handle, |_, window, cx| {
            support::open_main_choices(window, cx, "proofread-review-menu");
            window.render_frame(cx);
        })
        .expect("open the Review menu");
        settle_until(cx, handle, |window| {
            asked_for_pulls(github) && !visible_label(window, "Looking for a pull request…")
        });
        cx.update_window(handle, |_, window, _| {
            let ids = menu_ids(window);
            assert!(ids.contains(&"proofread-review-preset/commit".to_owned()));
            assert!(
                !ids.contains(&"proofread-review-preset/pull".to_owned()),
                "no pull request is offered: {ids:?}"
            );
        })
        .unwrap();
        (handle, fixture)
    }

    #[gpui_kit::test]
    fn a_branch_without_a_pull_request_shows_only_the_local_items(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        only_local_items(cx, &github);
    }

    fn pulls_asked(github: &GitHub) -> usize {
        github
            .received()
            .iter()
            .filter(|request| request.target.contains("pulls?"))
            .count()
    }

    #[gpui_kit::test]
    fn a_lookup_that_fails_shows_only_the_local_items_and_is_asked_again_next_time(
        cx: &mut TestAppContext,
    ) {
        // No pull request of this repository at all: the forge answers 404.
        let github = GitHub::serving([]);
        let (handle, _fixture) = only_local_items(cx, &github);
        // The menu that stays open does not ask again.
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(pulls_asked(&github), 1, "asked once while the menu is open");
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, cx| {
            support::open_main_choices(window, cx, "proofread-review-menu");
            window.render_frame(cx);
        })
        .expect("open the Review menu again");
        settle_until(cx, handle, |_| pulls_asked(&github) == 2);
    }

    fn open_the_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| {
            open_pull_request(window, cx, PR_URL)
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-file-indicator").is_some()
        });
    }

    #[gpui_kit::test]
    fn unloading_the_provider_takes_the_reviews_inputs_with_it_and_keeps_its_draft(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([pull_request()]);
        let environment = Environment::new(github.url());
        let (handle, _view) = open_persistent(cx, &environment);
        open_the_pull_request(cx, handle);

        crate::support::plugins::write_line(cx, handle, "The reader's note");
        crate::support::plugins::press(cx, handle, "c");
        crate::support::plugins::type_text(cx, handle, "Words still being typed");
        cx.update_window(handle, |_, window, _| {
            assert!(
                visible_label(window, "The reader's note"),
                "the finding is on screen before the provider goes"
            );
            assert!(
                window.try_find("proofread-composer").is_some(),
                "the editor with the typed words is open"
            );
        })
        .unwrap();

        crate::support::plugins::turn_off_plugin(
            cx,
            handle,
            "dev.proofread.github",
            support::Asked::Yes,
        );
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-resume-off").is_some(),
                "the review says the provider is gone"
            );
            assert!(
                !visible_label(window, "The reader's note"),
                "the finding of a review nobody can see is not left on screen"
            );
            assert!(
                window.try_find("proofread-composer").is_none(),
                "the editor of that review is not left open over nothing"
            );
        })
        .unwrap();

        let drafts = std::fs::read_dir(environment.directory.path().join("state").join("drafts"))
            .expect("the drafts directory")
            .map(|entry| {
                let path = entry.expect("a draft file").path();
                std::fs::read_to_string(&path).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            drafts.contains("The reader's note"),
            "the finding was kept on this device: {drafts}"
        );
        assert!(
            drafts.contains("Words still being typed"),
            "the words being typed were written down before the editor closed: {drafts}"
        );
    }
}

mod sign_in {
    use std::time::Duration;

    use proofread_github_standin::{SIGN_IN_CODE, SignInState};

    use super::*;

    /// The host waits between polls on the test clock, which only moves when
    /// advanced.
    fn settle_polling(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        mut done: impl FnMut(&mut gpui_kit::Window) -> bool,
    ) {
        for _ in 0..600 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            let reached = cx
                .update_window(handle, |_, window, cx| {
                    window.render_frame(cx);
                    done(window)
                })
                .expect("render the Proofread window");
            if reached {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let alerts = cx
            .update_window(handle, |_, window, _| labels_of(window, Role::Alert))
            .unwrap_or_default();
        panic!("the workspace did not reach the expected state; alerts: {alerts:?}");
    }

    fn open_account_page(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| {
            open_pull_request(window, cx, PR_URL)
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            window.try_find("proofread-forge-connect").is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-forge-connect", cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    fn start_sign_in(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-account-sign-in", cx);
            window.render_frame(cx);
        })
        .unwrap();
        settle_polling(cx, handle, |window| {
            window.try_find("proofread-account-code").is_some()
        });
    }

    #[gpui_kit::test]
    fn signing_in_on_github_connects_the_account_and_opens_the_pull_request(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([pull_request()])
            .require_token(TOKEN, Hidden::AsNotFound)
            .signing_in(TOKEN);
        let environment = Environment::new(github.url()).with_github_sign_in(true);
        let (handle, _view) = open(cx, &environment);
        open_account_page(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-account-sign-in").label(),
                Some("Sign in on GitHub…")
            );
            assert!(window.find("proofread-account-paste").visible());
            assert!(
                window.try_find("proofread-account-token").is_none(),
                "signing in leads"
            );
        })
        .unwrap();

        start_sign_in(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                window.find("proofread-account-code").label(),
                Some(format!("Code {SIGN_IN_CODE}").as_str())
            );
            assert!(window.find("proofread-account-code").visible());
            assert!(window.find("proofread-account-waiting").visible());
            window.click("proofread-account-open", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(SIGN_IN_CODE),
            "the code is copied for GitHub's page"
        );
        cx.executor().advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("proofread-account-code").is_some());
            assert!(window.try_find("proofread-review-title").is_none());
        })
        .unwrap();

        github.clear_received();
        github.set_sign_in(SignInState::Approved);
        settle_polling(cx, handle, |window| {
            window.try_find("proofread-review-title").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-account-code").is_none(),
                "the settings closed"
            );
            assert!(visible_label(window, "fn two_reader() {}"));
            assert!(
                support::find_all_by_name(window, TOKEN).is_empty(),
                "the token is not shown anywhere"
            );
        })
        .unwrap();
        let received = github.received();
        let api: Vec<_> = received
            .iter()
            .filter(|request| request.target.starts_with("/repos/"))
            .collect();
        assert!(!api.is_empty());
        assert!(
            api.iter().all(|request| request.authorization.as_deref()
                == Some(format!("Bearer {TOKEN}").as_str())),
            "the approved token is attached to the API's requests: {api:?}"
        );
        assert!(
            received
                .iter()
                .filter(|request| request.target.starts_with("/login/"))
                .all(|request| request.authorization.is_none()
                    && !request
                        .body
                        .as_deref()
                        .unwrap_or_default()
                        .contains("secret")),
            "the sign-in carries no credential and no client secret: {received:?}"
        );
    }

    #[gpui_kit::test]
    fn a_sign_in_cancelled_on_github_says_so_and_can_be_started_again(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()])
            .require_token(TOKEN, Hidden::AsNotFound)
            .signing_in(TOKEN);
        let environment = Environment::new(github.url()).with_github_sign_in(true);
        let (handle, _view) = open(cx, &environment);
        open_account_page(cx, handle);
        start_sign_in(cx, handle);

        github.set_sign_in(SignInState::Denied);
        settle_polling(cx, handle, |window| {
            window
                .try_find("proofread-account-sign-in-problem")
                .is_some()
        });
        cx.update_window(handle, |_, window, _| {
            let problem = alert(window, "proofread-account-sign-in-problem");
            assert!(problem.contains("cancelled"), "{problem}");
            assert!(window.try_find("proofread-account-code").is_none());
            assert!(window.find("proofread-account-sign-in").visible());
        })
        .unwrap();

        github.set_sign_in(SignInState::Pending);
        start_sign_in(cx, handle);
        github.set_sign_in(SignInState::Approved);
        settle_polling(cx, handle, |window| {
            window.try_find("proofread-review-title").is_some()
        });
    }

    #[gpui_kit::test]
    fn cancelling_the_sign_in_stops_asking_github(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()])
            .require_token(TOKEN, Hidden::AsNotFound)
            .signing_in(TOKEN);
        let environment = Environment::new(github.url()).with_github_sign_in(true);
        let (handle, _view) = open(cx, &environment);
        open_account_page(cx, handle);
        start_sign_in(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-account-cancel", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        github.clear_received();
        github.set_sign_in(SignInState::Approved);
        for _ in 0..5 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            github.received().is_empty(),
            "nothing more was asked of GitHub: {:?}",
            github.received()
        );
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("proofread-review-title").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn no_sign_in_is_offered_when_only_the_api_address_was_moved(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()])
            .require_token(TOKEN, Hidden::AsNotFound)
            .signing_in(TOKEN);
        let environment = Environment::new(github.url()).with_github_sign_in(false);
        let (handle, _view) = open(cx, &environment);
        open_account_page(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-account-sign-in").is_none());
            assert!(window.find("proofread-account-token").visible());
        })
        .unwrap();
    }
}
