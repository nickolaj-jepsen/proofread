use serde_json::{Value, json};

use super::*;

const GO: &str = "language-server-go";
const FIELD: &str = "proofread-setting/language-server-go";
const PROBLEM: &str = "proofread-setting-problem/language-server-go";
const NONE_ALLOWED: &str = "proofread-code-none-allowed";

fn allowing(cx: &mut TestAppContext, text: &str) -> Reviewer {
    Reviewer::opening(cx, |root| {
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("the data directory");
        std::fs::write(data.join("code-approvals.json"), text).expect("the approvals");
        None
    })
}

fn approvals(reviewer: &Reviewer) -> String {
    let file = reviewer.root.path().join("data/code-approvals.json");
    std::fs::read_to_string(file).expect("the approvals")
}

fn row(repository: &str) -> String {
    format!("proofread-code-repository/{repository}")
}

#[gpui_kit::test]
fn a_program_is_typed_in_full_and_one_that_cannot_be_run_is_said(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    let program = reviewer.root.path().join("a gopls");
    let path = program.to_str().expect("a path in words");
    let enter = |cx: &mut TestAppContext, text: &str| {
        reviewer.press(cx, "secondary-a");
        reviewer.write(cx, text);
        reviewer.press(cx, "enter");
    };
    reviewer.settings_at(cx, "language server for Go");
    assert!(reviewer.keyboard_is_in(cx, FIELD));
    reviewer.frame(cx, |window| {
        assert_eq!(about(window, GO), "Looks for gopls when empty.");
        assert!(!shows(window, PROBLEM), "an empty field is no problem");
    });

    enter(cx, "gopls");
    reviewer.frame(cx, |window| {
        assert!(label_of(window, PROBLEM).is_some_and(|said| said.contains("full path")));
    });
    assert!(!reviewer.preferences().exists(), "it does not count");

    enter(cx, path);
    reviewer.until(cx, "that it is not there", |window| {
        label_of(window, PROBLEM)
            .is_some_and(|said| said == format!("There is no program {path} that can be run."))
    });
    support::wait_for_file(cx, &reviewer.preferences());
    assert_eq!(reviewer.saved(cx)["language_server_go"], json!(path));

    std::fs::write(&program, "#!/bin/sh\n").expect("the program");
    support::refocus(cx, reviewer.handle);
    // Whether a file can be run is its mode, which Windows does not have.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        reviewer.frame(cx, |window| {
            assert!(shows(window, PROBLEM), "not to be run")
        });
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&program, executable).expect("executable");
        support::refocus(cx, reviewer.handle);
    }
    reviewer.until(cx, "that it is there", |window| !shows(window, PROBLEM));

    reviewer.click(cx, "proofread-setting-reset/language-server-go");
    reviewer.until(cx, "an empty field", |window| {
        window.find(FIELD).value() == Some("")
    });
    assert_eq!(reviewer.saved(cx).get("language_server_go"), None);
}

#[gpui_kit::test]
fn the_page_opens_by_its_command_and_the_search_finds_it(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.settings_at(cx, "code navigation");
    reviewer.frame(cx, |window| {
        assert!(!row_is_seen(window, "theme"));
        assert!(row_is_seen(window, "language-server-rust"));
        assert!(
            label_of(window, "proofread-code-about").is_some_and(|said| said.contains("-click"))
        );
        assert!(shows(window, NONE_ALLOWED));
    });
    assert!(reviewer.keyboard_is_in(cx, "proofread-setting/language-server-rust"));
    reviewer.press(cx, "escape");
    for (typed, found) in [("zuban", "language-server-python"), ("gopls", GO)] {
        reviewer.press(cx, "secondary-,");
        reviewer.write(cx, typed);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        reviewer.until(cx, typed, |window| {
            row_is_seen(window, found) && !row_is_seen(window, "language-server-rust")
        });
        reviewer.press(cx, "escape");
        reviewer.press(cx, "escape");
        reviewer.until(cx, "the review", |window| !is_open(window));
    }
}

#[gpui_kit::test]
fn a_repository_is_no_longer_allowed_by_pointer_and_by_key(cx: &mut TestAppContext) {
    const ONE: &str = "/srv/one";
    const TWO: &str = "https://github.com/octo/two";
    let given = json!({
        "version": 1,
        "repositories": {(TWO): {"name": "two"}, (ONE): {"name": "one"}},
    });
    let reviewer = allowing(cx, &given.to_string());
    reviewer.settings_at(cx, "code navigation");
    reviewer.frame(cx, |window| {
        assert_eq!(
            label_of(window, &row(ONE)).as_deref(),
            Some("one. /srv/one")
        );
        assert!(shows(window, &row(TWO)) && !shows(window, NONE_ALLOWED));
    });
    let left = |reviewer: &Reviewer| -> Value {
        serde_json::from_str::<Value>(&approvals(reviewer)).expect("a document")["repositories"]
            .clone()
    };

    reviewer.click(cx, &format!("proofread-code-withdraw/{ONE}"));
    reviewer.until(cx, "the other alone", |window| {
        !shows(window, &row(ONE)) && shows(window, &row(TWO))
    });
    let next = format!("proofread-code-withdraw/{TWO}");
    assert!(
        reviewer.keyboard_is_in(cx, &next),
        "the keyboard goes to it"
    );
    cx.run_until_parked();
    assert_eq!(left(&reviewer), json!({(TWO): {"name": "two"}}));

    reviewer.press(cx, "enter");
    reviewer.until(cx, "none", |window| {
        !shows(window, &row(TWO)) && shows(window, NONE_ALLOWED)
    });
    cx.run_until_parked();
    assert_eq!(left(&reviewer), json!({}));
}

#[gpui_kit::test]
fn approvals_that_cannot_be_read_are_said_and_left_alone(cx: &mut TestAppContext) {
    let reviewer = allowing(cx, "{ not finished");
    reviewer.settings_at(cx, "code navigation");
    reviewer.frame(cx, |window| {
        let said = label_of(window, "proofread-code-approvals-problem");
        assert!(said.is_some_and(|said| said.contains("code-approvals.json")));
        assert!(shows(window, NONE_ALLOWED));
    });
    assert_eq!(approvals(&reviewer), "{ not finished");
}
