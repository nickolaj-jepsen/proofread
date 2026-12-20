//! Turning off, reloading and removing what an open review needs.

use proofread_github_standin::PullRequest;

use super::*;

const UNSENT: &str = "Why is there a second reader?";
const TYPED: &str = "Still being typed";
const TOOLS: &str = "dev.proofread.example.review-tools";
const TOOLS_FOLDER: &str = "review-tools-plugin";

fn reading(cx: &TestAppContext, github: &GitHub) -> (Computer, Session) {
    let computer = Computer {
        environment: Environment::new(github.url()),
    };
    let mut session = computer.start(cx);
    connect_account(&mut session.cx, &session.view, "github");
    open_pull_request(&mut session.cx, session.handle);
    press(&mut session.cx, session.handle, "]");
    write_line(&mut session.cx, session.handle, UNSENT);
    (computer, session)
}

#[gpui_kit::test]
fn turning_a_forge_off_closes_its_review_and_turning_it_on_reopens_it_where_it_was(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let (computer, mut session) = reading(cx, &github);
    press(&mut session.cx, session.handle, "c");
    type_text(&mut session.cx, session.handle, TYPED);
    let place = session.act(|window, _| support::read_path(window));
    assert!(place.is_some());

    session.page(GITHUB_ID);
    session.press_on("switch-page", GITHUB_ID);
    let asked = session.label(QUESTION).expect("the question");
    assert!(
        asked.starts_with("Turn off GitHub and close #12?")
            && asked.contains("Your findings and drafts are kept")
            && asked.contains("#12 opens again when you turn it back on."),
        "{asked}"
    );
    session.click(CANCEL);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);
    assert!(session.act(|window, _| support::plugin_is_on(window, GITHUB_ID)));

    session.press_on("switch-page", GITHUB_ID);
    session.click(CONFIRM);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::NotLoaded);
    assert!(
        session.act(|window, _| window.try_find("proofread-settings-pages").is_some()),
        "the settings stay"
    );
    let kept = computer.environment.review_files();
    let text: String = kept
        .values()
        .map(|file| String::from_utf8_lossy(file).into_owned())
        .collect();
    assert!(text.contains(UNSENT) && text.contains(TYPED), "{text}");
    session.close();
    assert!(session.act(|window, _| !visible(window, "proofread-review-title")));
    session.saved();

    // The same after a restart, where only the plugin could say what it opens.
    let mut later = computer.start(cx);
    assert_eq!(later.status(GITHUB_ID), PluginStatus::NotLoaded);
    later.click("proofread-resume-plugins");
    later.press_on("switch-list", GITHUB_ID);
    later.close();
    later.until(|window| visible(window, "proofread-review-title"));
    assert_eq!(later.act(|window, _| support::read_path(window)), place);

    session.click("proofread-resume-turn-on");
    session.until(|window| visible(window, "proofread-review-title"));
    assert_eq!(session.act(|window, _| support::read_path(window)), place);
    show_draft(&mut session.cx, session.handle);
    session.act(|window, _| {
        row_with(window, UNSENT);
        assert!(
            support::writing_rows(window)
                .iter()
                .any(|row| row.contains(TYPED)),
            "{:?}",
            support::writing_rows(window)
        );
    });
}

#[gpui_kit::test]
fn a_review_that_is_being_sent_is_not_cut_off(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let (_computer, mut session) = reading(cx, &github);
    let held = github.hold_next_review();
    press(&mut session.cx, session.handle, "s");
    session.click("proofread-finish-verdict/approve");
    session
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_secs(2));
    session.until(|window| window.try_find("proofread-finish-ready").is_some());
    press(&mut session.cx, session.handle, "secondary-shift-enter");
    session.until(|_| github.review_posts().len() == 1);

    press(&mut session.cx, session.handle, "escape");
    session.page(GITHUB_ID);
    session.press_on("switch-page", GITHUB_ID);
    assert_eq!(
        session
            .label("proofread-plugin-question-blocked")
            .as_deref(),
        Some("A review is being sent through it. Wait until that is done.")
    );
    session.click(CONFIRM);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);

    held.release();
    session.until(|window| {
        window
            .try_find("proofread-plugin-question-blocked")
            .is_none()
    });
    assert!(session.label(QUESTION).is_some(), "it can be answered now");
    session.click(CONFIRM);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::NotLoaded);
    assert_eq!(github.review_posts().len(), 1);
}

#[gpui_kit::test]
fn the_filter_in_use_is_named_before_its_plugin_is_turned_off(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url()).with_manual(&[TOOLS_FOLDER]),
    };
    let mut session = computer.start(cx);
    session.approve(TOOLS);
    open_pull_request(&mut session.cx, session.handle);
    session.click("proofread-file-filter-open");
    session.click(&format!("proofread-file-filter-choice/{TOOLS}/docs-only"));
    session.press_on("turn-off", TOOLS);
    assert_eq!(
        session.label(QUESTION).as_deref(),
        Some("Turn off Example review tools?\nEvery file is listed again.")
    );
    session.click(CONFIRM);
    assert_eq!(session.status(TOOLS), PluginStatus::NotLoaded);
    session.close();
    assert!(session.act(|window, _| visible(window, "proofread-review-title")));
}

const ANALYZER: &str = "dev.proofread.fixture.analyzer";

#[gpui_kit::test]
fn what_other_plugins_do_for_the_review_is_named_too(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url())
            .with_manual(&["analyzer-plugin"])
            .with_manual_changed("analyzer-plugin", "this.hold = false;", "this.hold = true;"),
    };
    let mut session = computer.start(cx);
    session.approve(ANALYZER);
    open_pull_request(&mut session.cx, session.handle);
    support::run_command_via(&mut session.cx, session.handle, "run an analyzer");
    session.until(|window| window.try_find("proofread-analyzers").is_some());
    session.click("proofread-analyzer-run/example-analyzer");
    session.page(GITHUB_ID);
    session.press_on("switch-page", GITHUB_ID);
    let asked = session.label(QUESTION).expect("the question");
    assert!(
        asked.ends_with("Example analyzer stops, and adds nothing."),
        "{asked}"
    );
}

fn rename_in_use(computer: &Computer, session: &mut Session) {
    session.approve(TOOLS);
    open_pull_request(&mut session.cx, session.handle);
    session.click("proofread-file-filter-open");
    session.click(&format!("proofread-file-filter-choice/{TOOLS}/docs-only"));
    std::fs::rename(computer.folder(TOOLS_FOLDER), computer.folder("elsewhere"))
        .expect("move the plugin");
    session.plugins();
    session.click("proofread-plugins-look-again");
    session.press_on("review", TOOLS);
}

fn with_tools(github: &GitHub) -> Computer {
    Computer {
        environment: Environment::new(github.url()).with_manual(&[TOOLS_FOLDER]),
    }
}

#[gpui_kit::test]
fn approving_what_runs_from_its_old_folder_asks_before_it_takes_its_place(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = with_tools(&github);
    let mut session = computer.start(cx);
    rename_in_use(&computer, &mut session);
    assert!(session.says("moved", TOOLS).is_some());
    session.press_on("approve", TOOLS);
    assert_eq!(
        session.label(QUESTION).as_deref(),
        Some("Approve and load Example review tools?\nEvery file is listed again.")
    );
    session.click(CONFIRM);
    assert_eq!(session.status(TOOLS), PluginStatus::Loaded);
    assert_eq!(session.says("state", TOOLS), None);
    assert_eq!(session.says("changed", TOOLS), None, "the new folder runs");
}

#[gpui_kit::test]
fn reloading_withdrawing_and_removing_ask_where_the_review_uses_the_plugin(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let computer = with_tools(&github);
    let mut session = computer.start(cx);
    session.approve(TOOLS);
    open_pull_request(&mut session.cx, session.handle);
    session.click("proofread-file-filter-open");
    session.click(&format!("proofread-file-filter-choice/{TOOLS}/docs-only"));
    computer.change_manifest(TOOLS_FOLDER, |manifest| {
        manifest["version"] = "0.2.0".into()
    });
    session.plugins();
    session.click("proofread-plugins-look-again");
    session.press_on("open", TOOLS);
    for (button, title) in [
        ("reload", "Reload Example review tools?"),
        ("withdraw", "Withdraw the approval of Example review tools?"),
        ("remove", "Remove Example review tools?"),
    ] {
        session.press_on(button, TOOLS);
        session.until(|window| window.try_find(QUESTION).is_some());
        let asked = session.label(QUESTION).expect("the question");
        assert!(
            asked.starts_with(&format!("{title}\nEvery file is listed again.")),
            "{asked}"
        );
        session.click(CANCEL);
        assert_eq!(session.label(QUESTION), None);
        assert_eq!(session.status(TOOLS), PluginStatus::Loaded);
    }
}

#[gpui_kit::test]
fn reloading_a_forge_opens_the_same_revisions_again(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url()).with_bundled_changed(|_| ()),
    };
    let mut session = computer.start(cx);
    open_pull_request(&mut session.cx, session.handle);
    press(&mut session.cx, session.handle, "]");
    let place = session.act(|window, _| support::read_path(window));
    let revisions = session.label("proofread-review-detail");
    assert!(place.is_some() && revisions.is_some());

    let mut pushed: PullRequest = pull_request();
    pushed.head_sha = "1111111111111111111111111111111111111111";
    github.advance(pushed);
    let main = computer.root().join("bundled/github/main.js");
    let source = std::fs::read_to_string(&main).expect("the plugin");
    std::fs::write(&main, format!("{source}\n")).expect("change it");
    session.plugins();
    session.click("proofread-plugins-look-again");
    session.press_on("open", GITHUB_ID);
    session.press_on("reload", GITHUB_ID);
    let asked = session.label(QUESTION).expect("the question");
    assert!(
        asked.starts_with("Reload GitHub and open #12 again?"),
        "{asked}"
    );
    session.click(CONFIRM);
    session.close();
    session.until(|window| visible(window, "proofread-review-title"));
    assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);
    assert_eq!(session.act(|window, _| support::read_path(window)), place);
    let now = session
        .label("proofread-review-detail")
        .expect("the review");
    let at = |words: &str| {
        let mut parts = words.split(" · ");
        parts
            .find(|part| part.starts_with("at "))
            .map(str::to_owned)
    };
    assert_eq!(at(&now), revisions.as_deref().and_then(at), "{now}");
}

#[gpui_kit::test]
fn a_forge_turned_off_in_the_file_stops_once_its_review_is_left(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url()),
    };
    let mut session = computer.start(cx);
    open_pull_request(&mut session.cx, session.handle);
    let off = format!("\"plugins\": {{\"{GITHUB_ID}\": {{\"on\": false}}}}");
    support::write_preferences(&computer.workspace(), &off);
    support::refocus(&mut session.cx, session.handle);
    session.until(|_| true);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);
    session.act(|window, cx| support::run_command(window, cx, "Open sample review"));
    session.until(|_| true);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::NotLoaded);
}
