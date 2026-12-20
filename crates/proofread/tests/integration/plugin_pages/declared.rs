//! The settings a plugin declares, on its page and in the plugin that reads
//! them.

use super::*;

pub(super) const SETTINGS: &str = "dev.proofread.example.settings";
pub(super) const SETTINGS_FOLDER: &str = "settings-plugin";

pub(super) fn setting(id: &str, key: &str) -> String {
    format!("plugin-setting/{id}/{key}")
}

impl Computer {
    pub(super) fn declare(&self, folder: &str, change: impl FnOnce(&mut serde_json::Value)) {
        let path = self.folder(folder).join("proofread-plugin.json");
        let text = std::fs::read_to_string(&path).expect("what it declares");
        let mut declared = serde_json::from_str(&text).expect("a document");
        change(&mut declared);
        std::fs::write(&path, declared.to_string()).expect("change what it declares");
    }

    pub(super) fn kept(&self, id: &str) -> serde_json::Value {
        let text = self.preferences();
        if text.is_empty() {
            return serde_json::Value::Null;
        }
        let document: serde_json::Value = serde_json::from_str(&text).expect("a document");
        document["plugins"][id]["settings"].clone()
    }

    pub(super) fn write_preferences(&self, values: &str) {
        support::write_preferences(&self.workspace(), values);
    }
}

impl Session {
    /// Scrolls the page to the control and clicks it.
    pub(super) fn reach(&mut self, id: &str) {
        self.scroll_to(id);
        self.click(id);
    }

    pub(super) fn scroll_to(&mut self, id: &str) {
        for step in 0..80 {
            let is_seen = self.act(|window, _| {
                let pages = window.find("proofread-settings-pages").bounds();
                window.try_find(id.to_owned()).is_some_and(|target| {
                    target.visible() && pages.contains(&target.bounds().center())
                })
            });
            if is_seen {
                return;
            }
            let by = gpui_kit::px(if step < 30 { 60. } else { -40. });
            self.act(|window, cx| {
                window.scroll(
                    "proofread-settings-pages",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), by)),
                    cx,
                );
            });
        }
        panic!("{id} did not come into view");
    }

    pub(super) fn about(&mut self, id: &str, key: &str) -> String {
        let field = format!("proofread-setting-field/{}", setting(id, key));
        self.act(|window, _| {
            let field = window.find(field);
            field.description().unwrap_or_default().to_owned()
        })
    }

    /// What is wrong with the setting, said at its control.
    pub(super) fn problem(&mut self, id: &str, key: &str) -> Option<String> {
        let problem = format!("proofread-setting-problem/{}", setting(id, key));
        self.act(|window, _| {
            let said = window.try_find(problem)?;
            assert_eq!(said.role(), Some(gpui_kit::Role::Alert));
            said.label().map(str::to_owned)
        })
    }

    pub(super) fn has(&mut self, id: &str) -> bool {
        self.act(|window, _| window.try_find(id.to_owned()).is_some())
    }

    pub(super) fn control(&mut self, key: &str) -> String {
        format!("proofread-setting/{}", setting(SETTINGS, key))
    }

    pub(super) fn type_setting(&mut self, id: &str, key: &str, text: &str) {
        self.reach(&format!("proofread-setting/{}", setting(id, key)));
        press(&mut self.cx, self.handle, "secondary-a");
        type_text(&mut self.cx, self.handle, text);
    }

    pub(super) fn enter_setting(&mut self, id: &str, key: &str, text: &str) {
        self.type_setting(id, key, text);
        press(&mut self.cx, self.handle, "enter");
    }

    pub(super) fn typed(&mut self, key: &str) -> Option<String> {
        let field = self.control(key);
        self.act(|window, _| window.find(field).value().map(str::to_owned))
    }

    pub(super) fn choose(&mut self, key: &str, option: usize) {
        let button = self.control(key);
        self.reach(&button);
        self.act(|window, cx| window.within("popup-menu").click(option, cx));
    }

    pub(super) fn can_reset(&mut self, key: &str) -> bool {
        self.has(&format!(
            "proofread-setting-reset/{}",
            setting(SETTINGS, key)
        ))
    }

    /// The document of the example, which holds what it read.
    pub(super) fn handoff_says(&mut self, line: &str) {
        self.until(|window| preview_of(window).lines().any(|it| it == line));
    }
}

#[gpui_kit::test]
fn every_kind_of_setting_is_set_outlasts_a_restart_and_is_reset(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let templates = computer.root().join("templates");
    std::fs::create_dir(&templates).expect("a folder");
    let templates = templates.to_str().expect("a path in words").to_owned();
    let mut first = computer.start(cx);
    first.page(SETTINGS);
    assert_eq!(
        first
            .label(&format!("proofread-plugin-settings-before/{SETTINGS}"))
            .as_deref(),
        Some("You can fill these in before any of its code runs.")
    );
    assert_eq!(
        first.about(SETTINGS, "greeting"),
        "Required, and not set. The first line of the document."
    );
    first.enter_setting(SETTINGS, "greeting", "  Hello  ");
    assert_eq!(
        first.about(SETTINGS, "greeting"),
        "The first line of the document."
    );
    assert_eq!(first.typed("greeting").as_deref(), Some("Hello"));
    first.choose("tone", 1);
    let rows = first.control("rows");
    first.reach(&format!("{rows}/Increase"));
    first.enter_setting(SETTINGS, "wait", "9000");
    assert_eq!(first.typed("wait").as_deref(), Some("600"), "the most");
    let signed = first.control("signed");
    first.reach(&signed);
    let folder = first.control("folder");
    first.reach(&folder.replace("proofread-setting/", "proofread-setting-choose/"));
    let chosen = PathBuf::from(&templates);
    first
        .cx
        .simulate_path_prompt_response(move |_| Some(vec![chosen]));
    first.until(|_| true);
    computer.assert_never_ran(&mut first, SETTINGS);
    let kept = serde_json::json!({
        "greeting": "Hello",
        "tone": "warm",
        "rows": 4,
        "wait": 600,
        "signed": true,
        "folder": templates,
    });
    let same = |kept: &serde_json::Value, wanted: &serde_json::Value| {
        for (key, wanted) in wanted.as_object().expect("settings") {
            match wanted.as_f64() {
                Some(number) => assert_eq!(kept[key].as_f64(), Some(number), "{key}"),
                None => assert_eq!(&kept[key], wanted, "{key}"),
            }
        }
    };
    same(&computer.kept(SETTINGS), &kept);

    let mut second = computer.start(cx);
    second.page(SETTINGS);
    assert_eq!(second.typed("greeting").as_deref(), Some("Hello"));
    assert_eq!(second.typed("folder").as_deref(), Some(templates.as_str()));
    let tone = second.control("tone");
    assert_eq!(second.label(&tone).as_deref(), Some("Tone: Warm"));
    for key in ["greeting", "tone", "rows", "wait", "signed", "folder"] {
        assert!(second.can_reset(key), "{key}");
        second.reach(&format!(
            "proofread-setting-reset/{}",
            setting(SETTINGS, key)
        ));
        assert!(!second.can_reset(key), "{key}");
    }
    assert_eq!(second.typed("greeting").as_deref(), Some(""));
    assert_eq!(second.label(&tone).as_deref(), Some("Tone: Plain"));
    assert!(!computer.preferences().contains(SETTINGS));
}

#[gpui_kit::test]
fn what_is_typed_counts_once_it_is_left_and_only_if_it_is_accepted(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    session.type_setting(SETTINGS, "greeting", "Hello");
    assert!(computer.kept(SETTINGS).is_null(), "not while it is typed");
    session.close();
    assert_eq!(computer.kept(SETTINGS)["greeting"], "Hello");

    session.page(SETTINGS);
    session.enter_setting(SETTINGS, "wait", "soon");
    assert_eq!(
        session.problem(SETTINGS, "wait").as_deref(),
        Some("What is typed does not count. It has to be a number from 0 to 600.")
    );
    assert_eq!(
        session.about(SETTINGS, "wait"),
        "From 0 to 600 seconds.",
        "what it accepts is said before anything is typed"
    );
    session.enter_setting(SETTINGS, "folder", "templates");
    assert_eq!(
        session.problem(SETTINGS, "folder").as_deref(),
        Some("What is typed does not count. It has to be a full path, or one that starts with ~/.")
    );
    let missing = computer.root().join("later").display().to_string();
    session.enter_setting(SETTINGS, "folder", &missing);
    let about = format!("proofread-setting-field/{}", setting(SETTINGS, "folder"));
    session.until(|window| {
        window.find(about.clone()).description()
            == Some(format!("There is no folder {missing}.").as_str())
    });
    session.reach(&format!(
        "proofread-setting/{}",
        setting(SETTINGS, "greeting")
    ));
    press(&mut session.cx, session.handle, "secondary-a");
    session
        .cx
        .write_to_clipboard(gpui_kit::ClipboardItem::new_string("a".repeat(5000)));
    press(&mut session.cx, session.handle, "secondary-v");
    press(&mut session.cx, session.handle, "enter");
    let refused = session.problem(SETTINGS, "greeting").expect("why");
    assert!(
        refused.starts_with("What is typed does not count."),
        "{refused}"
    );
    assert_eq!(computer.kept(SETTINGS)["greeting"], "Hello");
}

#[gpui_kit::test]
fn a_setting_that_cannot_be_read_hides_no_other_and_the_page_says_why(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    computer.declare(SETTINGS_FOLDER, |declared| {
        declared["settings"][1]["type"] = "colour".into();
    });
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    for key in ["greeting", "rows", "folder"] {
        let field = session.control(key);
        assert!(
            session.has(&field) || session.has(&format!("{field}/Increase")),
            "{key}"
        );
    }
    let tone = session.control("tone");
    assert!(!session.has(&tone));
    assert_eq!(
        session
            .label(&format!("proofread-plugin-setting-problem-0/{SETTINGS}"))
            .as_deref(),
        Some("“Tone” cannot be shown: this Proofread does not know its type.")
    );
    let before = format!("proofread-plugin-settings-before/{SETTINGS}");
    assert!(session.has(&before));
    session.close();

    let declared = computer
        .folder(SETTINGS_FOLDER)
        .join("proofread-plugin.json");
    std::fs::write(declared, "{").expect("a file that is not whole");
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    assert!(session.has(&format!("proofread-plugin-setting-problem-0/{SETTINGS}")));
    assert!(!session.has(&before), "there is nothing to fill in");
}

#[gpui_kit::test]
fn a_long_choice_stays_in_its_page(cx: &mut TestAppContext) {
    let long = "Every finding of this review, ".repeat(3);
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    computer.declare(SETTINGS_FOLDER, |declared| {
        declared["settings"][1]["options"][0]["title"] = long[..80].into();
    });
    for (width, zoomed) in [(1280., false), (640., false), (640., true)] {
        let mut session = computer.start(cx);
        session.page(SETTINGS);
        let size = gpui_kit::size(gpui_kit::px(width), gpui_kit::px(480.));
        session.cx.simulate_window_resize(session.handle, size);
        if zoomed {
            for _ in 0..10 {
                press(&mut session.cx, session.handle, "secondary-=");
            }
        }
        let tone = session.control("tone");
        session.reach(&tone);
        session.act(|window, _| {
            let pages = window.find("proofread-settings-pages").bounds();
            let tone = window.find(tone).bounds();
            assert!(
                tone.left() > pages.left() && tone.right() < pages.right(),
                "{width}, {zoomed}: {tone:?} in {pages:?}"
            );
        });
    }
}

/// The settings are read with a handle that a plugin can pass on. It is good
/// for as long as the plugin runs.
#[gpui_kit::test]
fn a_handle_to_the_settings_ends_with_its_plugin(cx: &mut TestAppContext) {
    const OTHER: &str = "dev.proofread.example.borrower";
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url())
            .with_manual(&[SETTINGS_FOLDER])
            .with_bundled_changed(|bundled| {
                std::fs::remove_dir_all(bundled.join("markdown-handoff")).expect("one format");
            }),
    };
    let (lender, borrower) = (
        computer.folder(SETTINGS_FOLDER),
        computer.folder("borrower"),
    );
    std::fs::create_dir(&borrower).expect("its folder");
    for name in ["gpui-shell.json", "main.js", "proofread-plugin.json"] {
        std::fs::copy(lender.join(name), borrower.join(name)).expect("a copy");
    }
    let change = |path: &Path, from: &str, to: &str| {
        let text = std::fs::read_to_string(path).expect("a file");
        assert!(text.contains(from), "{from}");
        std::fs::write(path, text.replace(from, to)).expect("change it");
    };
    change(
        &lender.join("main.js"),
        "const settings = claim_settings();",
        "const settings = claim_settings(); globalThis.lent = settings;",
    );
    change(&borrower.join("gpui-shell.json"), SETTINGS, OTHER);
    change(
        &borrower.join("gpui-shell.json"),
        "Example settings",
        "Borrower",
    );
    let script = borrower.join("main.js");
    change(&script, "FORMAT = \"settings\"", "FORMAT = \"borrower\"");
    change(
        &script,
        "const read = (key) =>",
        "const read = (key) => key === \"greeting\" ? borrow() :",
    );
    change(
        &script,
        "const settings = claim_settings();",
        "const settings = claim_settings();
         const borrow = () => {
           try { return `borrowed: ${read_setting(globalThis.lent, \"greeting\")}`; }
           catch (error) { return \"borrowed: refused\"; }
         };",
    );

    let mut session = computer.start(cx);
    connect_account(&mut session.cx, &session.view, "github");
    session.page(SETTINGS);
    session.enter_setting(SETTINGS, "greeting", "Hello");
    session.close();
    for id in [SETTINGS, OTHER] {
        session.approve(id);
        session.close();
    }
    open_pull_request(&mut session.cx, session.handle);
    write_line(&mut session.cx, session.handle, "Why is this here?");
    begin_handoff(&mut session.cx, session.handle);
    session.until(|window| !preview_of(window).is_empty());
    if !session.act(|window, _| preview_of(window).contains("borrowed")) {
        session.click("proofread-finish-handoff-change-format");
    }
    session.handoff_says("borrowed: Hello");

    session.page(SETTINGS);
    session.reach(&format!("proofread-plugin-switch-page/{SETTINGS}"));
    session.until(|window| window.try_find(QUESTION).is_none());
    assert_eq!(session.status(SETTINGS), PluginStatus::NotLoaded);
    session.close();
    // So that the document is written again.
    session.page(OTHER);
    session.reach(&format!("proofread-setting/{}", setting(OTHER, "signed")));
    session.close();
    session.handoff_says("borrowed: refused");
}

#[gpui_kit::test]
fn a_value_in_the_file_that_is_not_accepted_counts_as_not_set_and_stays(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let values = format!(
        r#""plugins": {{"{SETTINGS}": {{"settings": {{"tone": "loud", "rows": 99, "greeting": "Hi"}}}}}}"#
    );
    computer.write_preferences(&values);
    let before = computer.preferences();
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    let tone = session.control("tone");
    assert_eq!(session.label(&tone).as_deref(), Some("Tone: Plain"));
    assert_eq!(session.typed("greeting").as_deref(), Some("Hi"));
    let rows = format!("proofread-setting-value/{}", setting(SETTINGS, "rows"));
    assert_eq!(session.label(&rows).as_deref(), Some("3 rows"));
    assert_eq!(computer.preferences(), before);
}

#[gpui_kit::test]
fn a_managed_value_of_a_plugin_is_said_and_changes_last_until_restart(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let managed = computer.workspace().with_file_name("config/managed.json");
    support::write_settings(
        &managed,
        &format!(
            r#""managed_by": "Home Manager", "plugins": {{"{SETTINGS}": {{"settings": {{"signed": true}}}}}}"#
        ),
    );
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    let signed = session.control("signed");
    let is_on = |session: &mut Session| {
        let signed = signed.clone();
        session.act(|window, _| window.find(signed).checked())
    };
    assert_eq!(is_on(&mut session), Some(true));
    assert_eq!(
        session.about(SETTINGS, "signed"),
        "Set by Home Manager. A change here lasts until restart."
    );
    session.reach(&signed);
    assert_eq!(is_on(&mut session), Some(false));
    assert_eq!(
        session.about(SETTINGS, "signed"),
        "On in Home Manager. Your change lasts until restart."
    );
    assert!(computer.kept(SETTINGS).is_null());
}

#[gpui_kit::test]
fn a_plugin_reads_what_was_filled_in_before_it_ran_and_every_change_after(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url())
            .with_manual(&[SETTINGS_FOLDER])
            .with_bundled_changed(|bundled| {
                std::fs::remove_dir_all(bundled.join("markdown-handoff")).expect("one format");
            }),
    };
    let mut session = computer.start(cx);
    connect_account(&mut session.cx, &session.view, "github");
    session.page(SETTINGS);
    session.enter_setting(SETTINGS, "greeting", "Hello");
    session.close();
    session.approve(SETTINGS);
    session.close();
    open_pull_request(&mut session.cx, session.handle);
    write_line(&mut session.cx, session.handle, "Why is this here?");
    begin_handoff(&mut session.cx, session.handle);
    session.handoff_says("greeting: \"Hello\"");
    for line in [
        "tone: \"plain\"",
        "rows: 3",
        "wait: null",
        "signed: false",
        "folder: null",
    ] {
        session.handoff_says(line);
    }

    session.page(SETTINGS);
    session.enter_setting(SETTINGS, "greeting", "Goodbye");
    session.enter_setting(SETTINGS, "folder", "~/templates");
    session.close();
    session.handoff_says("greeting: \"Goodbye\"");
    let home = std::env::home_dir().expect("a home");
    let templates = home.join("templates").display().to_string();
    session.handoff_says(&format!("folder: {templates:?}"));

    // Also one that is changed in the file.
    computer.write_preferences(&format!(
        r#""plugins": {{"{SETTINGS}": {{"settings": {{"rows": 5}}}}}}"#
    ));
    support::refocus(&mut session.cx, session.handle);
    session.handoff_says("rows: 5");
    session.handoff_says("greeting: null");
}

#[gpui_kit::test]
fn settings_stay_while_a_plugin_is_off_and_when_an_update_drops_them(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut first = computer.start(cx);
    first.approve(SETTINGS);
    first.page(SETTINGS);
    first.enter_setting(SETTINGS, "greeting", "Hello");
    first.enter_setting(SETTINGS, "wait", "30");
    first.reach(&format!("proofread-plugin-switch-page/{SETTINGS}"));
    assert_eq!(first.status(SETTINGS), PluginStatus::NotLoaded);
    assert_eq!(first.typed("greeting").as_deref(), Some("Hello"));
    first.enter_setting(SETTINGS, "greeting", "Hello again");
    first.saved();

    computer.declare(SETTINGS_FOLDER, |declared| {
        let settings = declared["settings"].as_array_mut().expect("settings");
        settings.retain(|it| it["key"] != "wait");
    });
    let mut second = computer.start(cx);
    second.page(SETTINGS);
    assert_eq!(second.typed("greeting").as_deref(), Some("Hello again"));
    let wait = second.control("wait");
    assert!(!second.has(&wait));
    assert_eq!(computer.kept(SETTINGS)["wait"].as_f64(), Some(30.));

    second.reach(&format!("proofread-plugin-remove/{SETTINGS}"));
    second.until(|window| window.try_find(QUESTION).is_some());
    let asked = second.label(QUESTION).expect("the question");
    assert!(
        asked.contains("Its settings: Greeting, what older versions left"),
        "{asked}"
    );
    second.reach(CONFIRM);
    second.until(|window| window.try_find("proofread-plugins-said").is_some());
    assert!(!computer.preferences().contains(SETTINGS));
}

#[gpui_kit::test]
fn a_declared_setting_is_found_in_the_palette_and_the_search(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.act(|window, cx| support::run_command(window, cx, "Example settings: Greeting…"));
    let field = session.control("greeting");
    assert!(session.act(|window, _| visible(window, &field)));
    type_text(&mut session.cx, session.handle, "Hi");
    assert_eq!(
        session.typed("greeting").as_deref(),
        Some("Hi"),
        "the keyboard is in it"
    );
    session.close();

    session.act(|window, cx| support::run_command(window, cx, "Settings…"));
    type_text(&mut session.cx, session.handle, "Greeting");
    session.until(|window| visible(window, &field));
}

#[gpui_kit::test]
fn a_plugin_that_declares_nothing_has_no_settings_group(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER, SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page(VIEWER);
    assert!(!session.has("proofread-settings-heading/Settings"));
    session.close();
    session.page(SETTINGS);
    assert!(session.has("proofread-settings-heading/Settings"));
}

#[gpui_kit::test]
fn a_plugin_that_writes_handoffs_says_when_a_change_applies(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    let next = |id: &str| format!("proofread-plugin-settings-next/{id}");
    session.page(MARKDOWN_ID);
    assert_eq!(
        session.label(&next(MARKDOWN_ID)).as_deref(),
        Some("Changes apply to the next handoff you prepare.")
    );
    session.close();
    session.page(SETTINGS);
    assert!(
        !session.has(&next(SETTINGS)),
        "only its code says what it adds"
    );
}
