//! What a person enters for a plugin to keep secret.

use gpui_kit::test::TestQueryExt as _;

use super::declared::{SETTINGS, SETTINGS_FOLDER, setting};
use super::*;

pub(super) const SECRET: &str = "made-up-key-0123456789";
pub(super) const API_KEY: &str = "api_key";

fn files_under(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_type().expect("its type").is_dir() {
                folders.push(entry.path());
            } else if !entry.path().is_dir() {
                files.push(entry.path());
            }
        }
    }
    files
}

impl Computer {
    fn secrets(&self) -> PathBuf {
        self.root().join("data/plugin-secrets")
    }

    pub(super) fn secret(&self, id: &str) -> PathBuf {
        self.secrets().join(id).join(API_KEY)
    }

    /// Every file that holds the text, in whatever folder of this computer.
    pub(super) fn files_with(&self, text: &str) -> Vec<PathBuf> {
        let mut files = files_under(self.root());
        files.retain(|file| {
            let bytes = std::fs::read(file).expect("a file");
            bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        });
        files
    }
}

impl Session {
    pub(super) fn secret_part(&mut self, part: &str, id: &str) -> Option<String> {
        self.label(&format!("proofread-secret-{part}/{}", setting(id, API_KEY)))
    }

    pub(super) fn reach_secret(&mut self, part: &str, id: &str) {
        self.reach(&format!("proofread-secret-{part}/{}", setting(id, API_KEY)));
    }

    fn type_secret(&mut self, id: &str, text: &str) {
        self.reach_secret("set", id);
        type_text(&mut self.cx, self.handle, text);
    }

    pub(super) fn enter_secret(&mut self, id: &str, text: &str) {
        self.type_secret(id, text);
        self.reach_secret("save", id);
        self.saved();
        self.until(|_| true);
    }

    /// What the window says anywhere, to people and to assistive technology.
    pub(super) fn says_anywhere(&mut self, text: &str) -> bool {
        self.act(|window, _| {
            window.elements().iter().any(|element| {
                [element.label(), element.value(), element.description()]
                    .into_iter()
                    .flatten()
                    .any(|said| said.contains(text))
            })
        })
    }
}

#[gpui_kit::test]
fn a_secret_is_set_replaced_and_removed_and_is_in_no_file_but_its_own(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    assert_eq!(
        session.about(SETTINGS, API_KEY),
        "Kept in a file only you can read. The plugin can read it too."
    );
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );
    assert_eq!(session.secret_part("remove", SETTINGS), None);
    session.enter_secret(SETTINGS, SECRET);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Set")
    );
    assert!(!session.says_anywhere(SECRET), "it is never shown again");
    computer.assert_never_ran(&mut session, SETTINGS);
    let file = computer.secret(SETTINGS);
    assert_eq!(std::fs::read_to_string(&file).expect("the secret"), SECRET);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| {
            let found = std::fs::metadata(path).expect("it");
            found.permissions().mode() & 0o777
        };
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(&computer.secrets()), 0o700);
    }

    session.close();
    session.approve(SETTINGS);
    session.saved();
    assert_eq!(computer.files_with(SECRET), std::slice::from_ref(&file));

    let mut later = computer.start(cx);
    later.page(SETTINGS);
    assert_eq!(later.secret_part("state", SETTINGS).as_deref(), Some("Set"));
    assert_eq!(
        later.secret_part("set", SETTINGS).as_deref(),
        Some("Replace API key…")
    );
    later.enter_secret(SETTINGS, "  another made-up key \n");
    assert_eq!(
        std::fs::read_to_string(&file).expect("it"),
        "another made-up key"
    );
    assert!(computer.files_with(SECRET).is_empty());
    later.reach_secret("remove", SETTINGS);
    later.saved();
    later.until(|_| true);
    assert_eq!(
        later.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );
    assert!(!file.exists());
}

#[gpui_kit::test]
fn what_is_typed_of_a_secret_goes_when_it_is_left(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    session.type_secret(SETTINGS, SECRET);
    assert!(!session.says_anywhere(SECRET), "it is masked");
    press(&mut session.cx, session.handle, "secondary-a");
    press(&mut session.cx, session.handle, "secondary-c");
    let copied = session
        .cx
        .read_from_clipboard()
        .and_then(|item| item.text());
    assert_ne!(copied.as_deref(), Some(SECRET));
    session.reach_secret("cancel", SETTINGS);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );

    session.type_secret(SETTINGS, SECRET);
    session.close();
    session.page(SETTINGS);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );
    session.saved();
    assert!(computer.files_with(SECRET).is_empty());
}

#[gpui_kit::test]
fn a_key_of_several_lines_is_pasted_as_it_is_and_one_too_long_is_refused(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    let paste = |session: &mut Session, text: String| {
        session.reach_secret("set", SETTINGS);
        let item = gpui_kit::ClipboardItem::new_string(text);
        session.cx.write_to_clipboard(item);
        press(&mut session.cx, session.handle, "secondary-v");
    };
    paste(
        &mut session,
        "\n  first line\n  second line\nthird\n".to_owned(),
    );
    assert_eq!(
        session.secret_part("pasted", SETTINGS).as_deref(),
        Some("Pasted, 3 lines")
    );
    // What was pasted is saved from the keyboard, as what is typed is.
    press(&mut session.cx, session.handle, "enter");
    session.saved();
    session.until(|_| true);
    let kept = std::fs::read_to_string(computer.secret(SETTINGS)).expect("it");
    assert_eq!(kept, "first line\n  second line\nthird");

    paste(&mut session, "a\n".repeat(40_000));
    session.reach_secret("save", SETTINGS);
    assert_eq!(
        session.problem(SETTINGS, API_KEY).as_deref(),
        Some("It is longer than 64 KB, the most that can be kept.")
    );
    session.saved();
    let still = std::fs::read_to_string(computer.secret(SETTINGS)).expect("it");
    assert_eq!(still, kept);
}

#[gpui_kit::test]
fn a_secret_that_cannot_be_saved_is_said_and_never_shown_as_set(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    std::fs::create_dir_all(computer.root().join("data")).expect("the data folder");
    std::fs::write(computer.secrets(), "in the way").expect("a file");
    session.page(SETTINGS);
    session.enter_secret(SETTINGS, SECRET);
    let problem = session.problem(SETTINGS, API_KEY).expect("why");
    assert!(problem.starts_with("It could not be saved: "), "{problem}");
    assert!(!problem.contains(SECRET));
    assert_eq!(
        session.secret_part("state", SETTINGS),
        None,
        "it can be tried again"
    );

    std::fs::remove_file(computer.secrets()).expect("clear the way");
    session.reach_secret("save", SETTINGS);
    session.saved();
    session.until(|_| true);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Set")
    );
    assert_eq!(session.problem(SETTINGS, API_KEY), None);
}

#[gpui_kit::test]
fn a_secret_is_typed_and_saved_or_left_from_the_keyboard(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    session.type_secret(SETTINGS, SECRET);
    for part in ["save", "cancel"] {
        press(&mut session.cx, session.handle, "tab");
        let button = format!("proofread-secret-{part}/{}", setting(SETTINGS, API_KEY));
        let is_focused = session.act(|window, _| window.find(button).focused());
        assert_eq!(is_focused, Some(true), "{part}");
    }
    press(&mut session.cx, session.handle, "shift-tab");
    press(&mut session.cx, session.handle, "enter");
    session.saved();
    let kept = std::fs::read_to_string(computer.secret(SETTINGS)).expect("it");
    assert_eq!(kept, SECRET);
}

#[gpui_kit::test]
fn a_secret_written_in_the_preferences_is_said_to_be_unused_and_deleted(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    computer.write_preferences(&format!(
        r#""plugins": {{"{SETTINGS}": {{"settings": {{"api_key": "{SECRET}", "rows": 4}}}}}}"#
    ));
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );
    assert_eq!(
        session.problem(SETTINGS, API_KEY).as_deref(),
        Some("preferences.json holds a value for it, which is not used and not kept secret.")
    );
    assert!(!session.says_anywhere(SECRET));
    session.reach_secret("forget", SETTINGS);
    session.saved();
    session.until(|_| true);
    assert_eq!(session.problem(SETTINGS, API_KEY), None);
    assert_eq!(session.secret_part("forget", SETTINGS), None);
    assert!(computer.files_with(SECRET).is_empty());
    assert_eq!(computer.kept(SETTINGS)["rows"].as_f64(), Some(4.));
}

#[gpui_kit::test]
fn a_secret_an_update_asks_for_no_more_is_named_and_removed(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut first = computer.start(cx);
    first.page(SETTINGS);
    first.enter_secret(SETTINGS, SECRET);
    let row = format!("plugin-secrets-unasked/{SETTINGS}");
    assert!(!first.has(&format!("proofread-setting-field/{row}")));
    computer.declare(SETTINGS_FOLDER, |declared| {
        let settings = declared["settings"].as_array_mut().expect("settings");
        settings.retain(|it| it["key"] != API_KEY);
    });
    let mut second = computer.start(cx);
    second.page(SETTINGS);
    let about = second.act(|window, _| {
        let row = window.find(format!("proofread-setting-field/{row}"));
        row.description().map(str::to_owned)
    });
    assert_eq!(about.as_deref(), Some("Still kept from before: api_key."));
    second.reach(&format!("proofread-secret-remove/{row}"));
    second.saved();
    second.until(|_| true);
    assert!(!second.has(&format!("proofread-setting-field/{row}")));
    assert!(computer.files_with(SECRET).is_empty());
}

#[gpui_kit::test]
fn a_secret_changed_on_disk_is_seen_by_looking_again(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    std::fs::create_dir_all(computer.secrets().join(SETTINGS)).expect("its folder");
    std::fs::write(computer.secret(SETTINGS), SECRET).expect("a secret");
    #[cfg(unix)]
    let mode = |path: &Path| {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).expect("it").permissions().mode() & 0o077
    };
    #[cfg(unix)]
    assert_ne!(mode(&computer.secret(SETTINGS)), 0, "others can read it");
    for state in ["Set", "Not set"] {
        session.plugins();
        session.click("proofread-plugins-look-again");
        session.close();
        session.page(SETTINGS);
        assert_eq!(
            session.secret_part("state", SETTINGS).as_deref(),
            Some(state)
        );
        session.close();
        #[cfg(unix)]
        if state == "Set" {
            for path in [computer.secret(SETTINGS), computer.secrets()] {
                assert_eq!(mode(&path), 0, "{}", path.display());
            }
        }
        std::fs::remove_file(computer.secret(SETTINGS)).ok();
    }
}

#[gpui_kit::test]
fn an_approved_plugin_reads_its_secret_and_every_change_of_it(cx: &mut TestAppContext) {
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
    session.enter_secret(SETTINGS, SECRET);
    session.close();
    session.approve(SETTINGS);
    session.close();
    open_pull_request(&mut session.cx, session.handle);
    write_line(&mut session.cx, session.handle, "Why is this here?");
    begin_handoff(&mut session.cx, session.handle);
    session.handoff_says(&format!("api_key: {} characters", SECRET.len()));

    session.page(SETTINGS);
    session.enter_secret(SETTINGS, "1234567");
    session.close();
    session.handoff_says("api_key: 7 characters");
    session.page(SETTINGS);
    session.reach_secret("remove", SETTINGS);
    session.close();
    session.handoff_says("api_key: none");
}

#[gpui_kit::test]
fn an_update_that_asks_for_a_secret_is_noted_until_it_is_seen(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let declared = computer
        .folder(SETTINGS_FOLDER)
        .join("proofread-plugin.json");
    let whole = std::fs::read(&declared).expect("what it declares");
    computer.declare(SETTINGS_FOLDER, |declared| {
        let settings = declared["settings"].as_array_mut().expect("settings");
        settings.retain(|it| it["key"] != API_KEY);
    });
    let mut first = computer.start(cx);
    first.approve(SETTINGS);
    first.saved();

    std::fs::write(&declared, whole).expect("the update");
    let mut second = computer.start(cx);
    assert_eq!(second.status(SETTINGS), PluginStatus::Loaded);
    second.page(SETTINGS);
    let grew = second.says("grew", SETTINGS).expect("what is new");
    assert!(
        grew.contains("New: Read what you enter under “API key”."),
        "{grew}"
    );
    second.press_on("got-it", SETTINGS);
    assert_eq!(second.says("grew", SETTINGS), None);
    second.saved();
    let approvals = std::fs::read_to_string(computer.approvals()).expect("the approvals");
    assert!(approvals.contains("\"secret: api_key\""), "{approvals}");
}

/// Asks for the removal on the page and returns what is asked.
fn ask_to_remove(session: &mut Session, id: &str) -> String {
    session.reach(&format!("proofread-plugin-remove/{id}"));
    session.until(|window| window.try_find(QUESTION).is_some());
    session.label(QUESTION).expect("the question")
}

#[gpui_kit::test]
fn removing_a_plugin_deletes_its_secrets_and_the_question_names_them(cx: &mut TestAppContext) {
    let computer = Computer::with(&[SETTINGS_FOLDER, NETWORK_FOLDER]);
    let mut session = computer.start(cx);
    for id in [NETWORK, SETTINGS] {
        session.page(id);
        session.enter_secret(id, SECRET);
        session.close();
    }
    session.page(SETTINGS);
    session.enter_setting(SETTINGS, "greeting", "Hello");
    let asked = ask_to_remove(&mut session, SETTINGS);
    for part in [
        "Its settings: Greeting",
        "Its secret: API key. It still works at its service until you revoke it there",
    ] {
        assert!(asked.contains(part), "{part} in {asked}");
    }
    session.reach(CONFIRM);
    session.until(|window| window.try_find("proofread-plugins-said").is_some());
    assert_eq!(computer.files_with(SECRET), [computer.secret(NETWORK)]);
    assert!(!computer.secrets().join(SETTINGS).exists());
    assert!(!computer.preferences().contains(SETTINGS));
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_secret_that_could_not_be_deleted_with_its_plugin_is_said(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let computer = Computer::with(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page(SETTINGS);
    session.enter_secret(SETTINGS, SECRET);
    ask_to_remove(&mut session, SETTINGS);
    let folder = computer.secrets().join(SETTINGS);
    let set_mode = |mode: u32| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&folder, mode).expect("its permissions");
    };
    set_mode(0o500);
    session.reach(CONFIRM);
    session.until(|window| window.try_find("proofread-plugins-left").is_some());
    let left = session
        .label("proofread-plugins-left")
        .expect("what is left");
    set_mode(0o700);
    assert!(
        left.contains(&folder.display().to_string()) && !left.contains(SECRET),
        "{left}"
    );
    assert!(computer.secret(SETTINGS).exists());
}

#[gpui_kit::test]
fn a_waiting_plugin_with_every_kind_of_setting_is_filled_in_and_never_run(cx: &mut TestAppContext) {
    let computer = Computer::with(&[NETWORK_FOLDER]);
    let mut session = computer.start(cx);
    session.page(NETWORK);
    let asks = session.says("requests", NETWORK).expect("what it asks for");
    assert!(
        asks.contains("Read what you enter under “API key”"),
        "{asks}"
    );
    assert_eq!(
        session.about(NETWORK, "address"),
        "Required, and not set. An https address."
    );
    session.enter_setting(NETWORK, "address", "https://api.example.com");
    session.enter_secret(NETWORK, SECRET);
    for key in ["scope", "attempts", "keep_answers", "answers_folder"] {
        let field = format!("proofread-setting-field/{}", setting(NETWORK, key));
        assert!(
            session.act(|window, _| window.try_find(field).is_some()),
            "{key}"
        );
    }
    assert_eq!(computer.kept(NETWORK)["address"], "https://api.example.com");
    computer.assert_never_ran(&mut session, NETWORK);
}
