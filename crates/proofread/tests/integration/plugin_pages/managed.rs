//! What `managed.json` says of plugins and their secrets, and the page that
//! lists what differs from it.
#![cfg(unix)]

use std::os::unix::fs::symlink;

use gpui_kit::test::TestQueryExt as _;
use serde_json::{Value, json};

use super::declared::{SETTINGS, SETTINGS_FOLDER};
use super::secrets::{API_KEY, SECRET};
use super::*;

const LOOK_AGAIN: &str = "proofread-plugins-look-again";
const UNDO_ALL: &str = "proofread-managed-undo-all";
const NONE: &str = "proofread-managed-none";
const ABOUT: &str = "proofread-managed-about";
const FOOTER: &str = "proofread-plugins-about";
const FILE_PROBLEM: &str = "proofread-settings-problem";

impl Computer {
    /// Installs the fixtures as a tool does: each is a folder elsewhere, and a
    /// link to it stands among the plugins.
    fn linking(api: String, fixtures: &[&str]) -> Self {
        let computer = Self {
            environment: Environment::new(api).with_manual(fixtures),
        };
        std::fs::create_dir(computer.store("")).expect("the store");
        for name in fixtures {
            let installed = computer.folder(name);
            std::fs::rename(&installed, computer.store(name)).expect("move it");
            symlink(computer.store(name), installed).expect("link to it");
        }
        computer
    }

    fn installed(fixtures: &[&str]) -> Self {
        Self::linking("http://127.0.0.1:9".to_owned(), fixtures)
    }

    fn store(&self, name: &str) -> PathBuf {
        self.root().join("store").join(name)
    }

    fn managed(&self) -> PathBuf {
        self.environment.state_dir().join("config/managed.json")
    }

    fn manage(&self, mut document: Value) {
        document["version"] = 1.into();
        document["managed_by"] = "Home Manager".into();
        let file = self.managed();
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("the config folder");
        std::fs::write(file, document.to_string()).expect("managed.json");
    }

    fn manage_plugin(&self, id: &str, plugin: Value) {
        self.manage(json!({"plugins": {id: plugin}}));
    }

    fn manage_viewer(&self, on: bool) {
        let folder = self.store(VIEWER_FOLDER);
        self.manage_plugin(VIEWER, json!({"folder": folder, "on": on}));
    }

    /// Puts a changed copy in the place of the plugin.
    fn relink(&self, name: &str, to: &str, version: &str) {
        copy_directory(&self.store(name), &self.store(to));
        std::fs::remove_file(self.folder(name)).expect("the old link");
        symlink(self.store(to), self.folder(name)).expect("the new link");
        self.change_manifest(name, |manifest| manifest["version"] = version.into());
    }
}

impl Session {
    /// Also from another page.
    fn page_of(&mut self, id: &str) {
        self.close();
        self.page(id);
    }

    fn refocus(&mut self) {
        support::refocus(&mut self.cx, self.handle);
        self.until(|_| true);
    }

    /// Through the palette, until the settings show what it leads to.
    fn command(&mut self, name: &str, shows: &str) {
        self.close();
        self.act(|window, cx| support::run_command(window, cx, name));
        self.until(|window| visible(window, shows));
    }

    /// Clicks the switch of one of Proofread's own settings.
    fn flip(&mut self, name: &str, id: &str) {
        let switch = format!("proofread-setting/{id}");
        self.command(&format!("Settings: {name}…"), &switch);
        self.click(&switch);
    }

    fn look_again(&mut self) {
        self.command("Plugins…", LOOK_AGAIN);
        self.click(LOOK_AGAIN);
        self.until(|_| true);
    }

    fn differences_page(&mut self) {
        self.command("Settings: Home Manager…", ABOUT);
    }

    fn row(&mut self, id: &str) -> Option<String> {
        self.label(&format!("proofread-managed-row/{id}"))
    }

    fn rows(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let elements = window.elements();
            let rows = elements.iter().filter_map(|element| {
                let id = element.path().last()?.to_string();
                id.starts_with("proofread-managed-row/")
                    .then(|| element.label().unwrap_or_default().to_owned())
            });
            rows.collect()
        })
    }

    fn undo(&mut self, id: &str) {
        self.click(&format!("proofread-managed-undo/{id}"));
        self.until(|_| true);
    }

    /// What has the keyboard, by the path to it.
    fn focused(&mut self) -> String {
        self.act(|window, _| {
            let elements = window.elements();
            let focused = elements.iter().rfind(|it| it.focused() == Some(true));
            focused.map_or_else(String::new, |it| format!("{:?}", it.path()))
        })
    }

    fn switch_is_on(&mut self, id: &str) -> bool {
        self.act(|window, _| support::plugin_is_on(window, id))
    }
}

#[gpui_kit::test]
fn a_declared_plugin_runs_without_an_approval_and_its_page_says_who_gave_it(
    cx: &mut TestAppContext,
) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    computer.manage_viewer(true);
    let mut session = computer.start(cx);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(session.approval(VIEWER), PluginApproval::Declared);
    session.page_of(VIEWER);
    assert_eq!(
        session.says("identity", VIEWER),
        Some(format!(
            "Installed and approved by Home Manager · {VIEWER} · 0.1.0"
        ))
    );
    for part in ["state", "approve", "deny", "withdraw", "remove", "waits"] {
        assert_eq!(session.says(part, VIEWER), None, "{part}");
    }
    assert_eq!(
        session.says("kept-there", VIEWER).as_deref(),
        Some("Installed by Home Manager, so it is removed there.")
    );
    let host = session.view.clone();
    let refused = session.cx.update(|cx| {
        let host = host.read(cx).extensions().read(cx);
        host.look_at_removal(VIEWER)()
    });
    assert_eq!(
        refused.err().as_deref(),
        Some("managed.json declares it, so it is removed there.")
    );

    // A person's switch counts at once and is written nowhere.
    session.press_on("switch-page", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::NotLoaded);
    session.saved();
    assert!(!computer.approvals().exists());
    assert_eq!(computer.preferences(), "");
    let mut later = computer.start(cx);
    assert_eq!(later.status(VIEWER), PluginStatus::Loaded);
}

#[gpui_kit::test]
fn only_managed_json_and_only_the_declared_folder_approve(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    let declared = json!({VIEWER: {"folder": computer.store(VIEWER_FOLDER)}});
    computer.write_preferences(&format!(r#""plugins": {declared}"#));
    let mut session = computer.start(cx);
    computer.assert_never_ran(&mut session, VIEWER);
    session.page_of(VIEWER);
    assert!(session.says("approve", VIEWER).is_some());

    // The same id, behind a link that was swapped.
    computer.relink(VIEWER_FOLDER, "swapped", "0.1.0");
    computer.manage_viewer(true);
    let mut session = computer.start(cx);
    computer.assert_never_ran(&mut session, VIEWER);
    assert_eq!(
        session.approval(VIEWER),
        PluginApproval::Waiting { approved_at: None }
    );
    session.page_of(VIEWER);
    assert_eq!(
        session.says("moved", VIEWER),
        Some(format!(
            "Home Manager approved the plugin in {}. This one is another, so it asks.",
            computer.store(VIEWER_FOLDER).display()
        ))
    );
    assert!(session.says("approve", VIEWER).is_some());
}

#[gpui_kit::test]
fn a_copy_that_ran_is_not_said_to_have_never_run(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(VIEWER);
    session.saved();
    // The approval stays of the folder it was given for.
    std::fs::rename(computer.folder(VIEWER_FOLDER), computer.folder("elsewhere"))
        .expect("move the plugin");
    computer.manage_viewer(true);
    let mut session = computer.start(cx);
    assert_eq!(session.approval(VIEWER), PluginApproval::Declared);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    computer.manage(json!({}));
    let mut later = computer.start(cx);
    session.refocus();
    session.page_of(VIEWER);
    session.press_on("switch-page", VIEWER);
    assert_eq!(
        session.says("state", VIEWER).as_deref(),
        Some("Not approved. It does not run.")
    );
    later.page_of(VIEWER);
    assert_eq!(
        later.says("state", VIEWER).as_deref(),
        Some("Example text viewer is waiting for your approval. It does not run.")
    );
}

#[gpui_kit::test]
fn a_plugin_declared_while_its_removal_is_asked_about_stays(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(SETTINGS);
    session.page(SETTINGS);
    session.enter_setting(SETTINGS, "greeting", "Hello");
    session.reach(&format!("proofread-plugin-remove/{SETTINGS}"));
    session.until(|window| window.try_find(QUESTION).is_some());
    let folder = computer.store(SETTINGS_FOLDER);
    computer.manage_plugin(SETTINGS, json!({"folder": folder}));
    session.refocus();
    assert_eq!(session.approval(SETTINGS), PluginApproval::Declared);
    let before = computer.preferences();
    assert!(before.contains("Hello"), "{before}");
    session.reach(CONFIRM);
    assert_eq!(
        session.says("problem", SETTINGS).as_deref(),
        Some("It was not removed. managed.json declares it, so it is removed there.")
    );
    session.saved();
    assert_eq!(session.status(SETTINGS), PluginStatus::Loaded);
    assert!(computer.folder(SETTINGS_FOLDER).exists());
    assert_eq!(computer.preferences(), before);
}

#[gpui_kit::test]
fn the_list_of_plugins_says_what_runs_without_an_approval(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    let footer = |unless: &str| {
        format!(
            "A plugin is a folder in {}. It runs only after you approve it{unless}, and stays \
             approved when it updates.",
            computer.root().join("plugins").display()
        )
    };
    session.command("Plugins…", LOOK_AGAIN);
    assert_eq!(session.label(FOOTER), Some(footer("")));
    computer.manage_viewer(true);
    std::fs::create_dir_all(computer.root().join("data")).expect("the data folder");
    std::fs::write(computer.approvals(), "{").expect("damage the approvals");
    session.look_again();
    let declared = footer(", or when Home Manager installed it");
    assert_eq!(session.label(FOOTER), Some(declared));
    let problem = session
        .label("proofread-plugins-approvals")
        .expect("that they cannot be read");
    assert!(
        problem.contains("Until it can be read, none of your approvals counts"),
        "{problem}"
    );
}

#[gpui_kit::test]
fn a_bundled_id_cannot_be_taken_over(cx: &mut TestAppContext) {
    let computer = Computer {
        environment: Environment::new("http://127.0.0.1:9".to_owned())
            .with_first_party_installed_manually(&["markdown-handoff"])
            .with_bundled_changed(|_| ()),
    };
    let copy = std::fs::read_dir(computer.root().join("plugins"))
        .expect("the plugins")
        .next()
        .expect("the copy")
        .expect("its entry")
        .path();
    computer.manage_plugin(MARKDOWN_ID, json!({"folder": copy}));
    let mut session = computer.start(cx);
    assert_eq!(session.approval(MARKDOWN_ID), PluginApproval::NotNeeded);
    session.page_of(MARKDOWN_ID);
    let identity = session.says("identity", MARKDOWN_ID).expect("what it is");
    assert!(identity.starts_with("Bundled with Proofread"), "{identity}");
}

#[gpui_kit::test]
fn a_declaration_that_is_taken_away_stops_nothing_and_counts_no_more(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    computer.manage_viewer(true);
    let mut session = computer.start(cx);
    session.page_of(VIEWER);
    computer.manage(json!({}));
    session.refocus();
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(
        session.says("state", VIEWER).as_deref(),
        Some(
            "Example text viewer is not approved any more. It runs until you turn it off or \
             close Proofread."
        )
    );
    assert_eq!(
        session.says("moved", VIEWER).as_deref(),
        Some(
            "It was approved by Home Manager and is not any more, so it needs your approval to \
             run after a restart."
        )
    );
    let mut later = computer.start(cx);
    assert_eq!(later.status(VIEWER), PluginStatus::NotLoaded);
}

#[gpui_kit::test]
fn a_declared_switch_waits_for_the_next_start_or_for_apply_now(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    computer.manage_viewer(true);
    let mut session = computer.start(cx);
    session.page_of(VIEWER);
    computer.manage_viewer(false);
    session.refocus();
    session.look_again();
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    session.press_on("open", VIEWER);
    assert!(session.switch_is_on(VIEWER), "it runs");
    assert_eq!(
        session.says("waits", VIEWER).as_deref(),
        Some("Example text viewer is off in Home Manager. It runs until Proofread restarts.")
    );
    assert_eq!(session.says("note-0", VIEWER), None, "it is said once");
    session.press_on("apply", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::NotLoaded);
    assert_eq!(session.says("waits", VIEWER), None);
    assert!(!session.switch_is_on(VIEWER));

    computer.manage_viewer(true);
    session.refocus();
    assert_eq!(session.status(VIEWER), PluginStatus::NotLoaded);
    assert_eq!(
        session.says("waits", VIEWER).as_deref(),
        Some("Example text viewer is on in Home Manager. It starts when Proofread restarts.")
    );
    session.differences_page();
    assert!(
        session
            .label(&format!("proofread-managed-waits/{VIEWER}"))
            .is_some_and(|words| words.contains("is on in Home Manager"))
    );
    session.press_on("apply", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(
        session.label(NONE).as_deref(),
        Some("Nothing differs from Home Manager.")
    );
}

#[gpui_kit::test]
fn a_switch_that_is_not_declared_any_more_waits_and_is_applied(cx: &mut TestAppContext) {
    for (declared, is_turned_off) in [(false, false), (true, true)] {
        let computer = Computer::installed(&[]);
        computer.manage_plugin(GITHUB_ID, json!({"on": declared}));
        let mut session = computer.start(cx);
        session.page_of(GITHUB_ID);
        if is_turned_off {
            session.press_on("switch-page", GITHUB_ID);
        }
        assert_eq!(session.status(GITHUB_ID), PluginStatus::NotLoaded);
        computer.manage(json!({}));
        session.refocus();
        assert_eq!(session.status(GITHUB_ID), PluginStatus::NotLoaded);
        assert_eq!(session.says("not-loaded", GITHUB_ID), None);
        assert_eq!(
            session.says("waits", GITHUB_ID).as_deref(),
            Some("GitHub is not turned off any more. It starts when Proofread restarts.")
        );
        session.differences_page();
        assert_eq!(session.label(NONE), None);
        session.press_on("apply", GITHUB_ID);
        session.refocus();
        assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);
        session.page_of(GITHUB_ID);
        assert_eq!(session.says("waits", GITHUB_ID), None);
        assert_eq!(computer.preferences(), "");
    }
}

#[gpui_kit::test]
fn a_persons_switch_counts_until_what_is_declared_changes(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    computer.manage_viewer(false);
    let mut session = computer.start(cx);
    computer.assert_never_ran(&mut session, VIEWER);
    session.page_of(VIEWER);
    session.press_on("switch-page", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(
        session.says("note-0", VIEWER).as_deref(),
        Some("Off in Home Manager. Your change lasts until restart.")
    );
    session.refocus();
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);

    // On too now, so there is nothing to apply, and then off again.
    computer.manage_viewer(true);
    session.refocus();
    assert_eq!(session.says("waits", VIEWER), None);
    computer.manage_viewer(false);
    session.refocus();
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert!(session.says("waits", VIEWER).is_some());
    assert_eq!(computer.preferences(), "");
}

#[gpui_kit::test]
fn a_plugin_declared_while_proofread_runs_is_found_and_not_loaded(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    let link = computer.folder(VIEWER_FOLDER);
    std::fs::remove_file(&link).expect("not installed yet");
    let mut session = computer.start(cx);
    symlink(computer.store(VIEWER_FOLDER), &link).expect("install it");
    let folder = computer.store(VIEWER_FOLDER);
    computer.manage_plugin(VIEWER, json!({"folder": folder}));
    session.look_again();
    computer.assert_never_ran(&mut session, VIEWER);
    session.press_on("open", VIEWER);
    assert_eq!(
        session.says("waits", VIEWER).as_deref(),
        Some(
            "Example text viewer was installed by Home Manager. It starts when Proofread restarts."
        )
    );
    session.press_on("apply", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(session.says("waits", VIEWER), None);
}

#[gpui_kit::test]
fn another_declared_folder_is_loaded_once_it_is_applied(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    computer.manage_viewer(true);
    let mut session = computer.start(cx);
    session.page_of(VIEWER);
    computer.relink(VIEWER_FOLDER, "newer", "0.2.0");
    let newer = json!({"folder": computer.store("newer"), "on": true});
    computer.manage_plugin(VIEWER, newer);
    session.refocus();
    assert_eq!(
        session.says("waits", VIEWER).as_deref(),
        Some(
            "Example text viewer has changed. Version 0.2.0 is installed. Version 0.1.0 runs \
             until Proofread restarts."
        )
    );
    session.press_on("apply", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(session.says("waits", VIEWER), None);
    assert!(
        session
            .says("identity", VIEWER)
            .is_some_and(|words| words.ends_with("0.2.0"))
    );

    // What is in the folder is another, though the folder is not.
    computer.change_manifest(VIEWER_FOLDER, |manifest| {
        manifest["version"] = "0.3.0".into()
    });
    session.look_again();
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    session.press_on("open", VIEWER);
    let waits = session.says("waits", VIEWER).expect("that it waits");
    assert!(waits.contains("Version 0.2.0 runs"), "{waits}");
    let mut later = computer.start(cx);
    later.page_of(VIEWER);
    assert_eq!(later.says("waits", VIEWER), None);
}

#[gpui_kit::test]
fn apply_now_asks_where_the_open_review_needs_the_plugin(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url()),
    };
    computer.manage_plugin(GITHUB_ID, json!({"on": true}));
    let mut session = computer.start(cx);
    open_pull_request(&mut session.cx, session.handle);
    computer.manage_plugin(GITHUB_ID, json!({"on": false}));
    session.refocus();
    assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);
    session.act(|window, cx| support::run_command(window, cx, "Open sample review"));
    session.until(|_| true);
    assert_eq!(
        session.status(GITHUB_ID),
        PluginStatus::Loaded,
        "leaving the review does not stop it either"
    );
    open_pull_request(&mut session.cx, session.handle);

    session.page_of(GITHUB_ID);
    session.press_on("apply", GITHUB_ID);
    let asked = session.label(QUESTION).expect("the question");
    assert!(
        asked.starts_with("Turn off GitHub and close #12?"),
        "{asked}"
    );
    session.click(CANCEL);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);
    assert!(session.says("waits", GITHUB_ID).is_some());
    session.press_on("apply", GITHUB_ID);
    assert_eq!(session.says("waits", GITHUB_ID), None, "it is asked once");
    session.click(CONFIRM);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::NotLoaded);
    assert_eq!(computer.preferences(), "");
}

#[gpui_kit::test]
fn every_difference_is_listed_and_undone(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer::linking(github.url(), &[SETTINGS_FOLDER, VIEWER_FOLDER]);
    let settings = computer.store(SETTINGS_FOLDER);
    computer.manage(json!({
        "wrap_lines": false,
        "coverage": "automatic",
        "plugins": {
            SETTINGS: {"folder": settings, "settings": {"rows": 2, "signed": true}},
            VIEWER: {"folder": computer.store(VIEWER_FOLDER), "on": false},
        },
    }));
    let mut session = computer.start(cx);
    open_pull_request(&mut session.cx, session.handle);
    press(&mut session.cx, session.handle, "]");
    let place = session.act(|window, _| support::read_path(window));
    session.differences_page();
    assert_eq!(
        session.label(NONE).as_deref(),
        Some("Nothing differs from Home Manager.")
    );
    assert_eq!(
        session.label(ABOUT).as_deref(),
        Some(
            "Home Manager sets some of your settings. A change to one of them lasts until restart."
        )
    );

    session.flip("wrap long lines", "wrap-lines");
    session.page_of(SETTINGS);
    let rows = session.control("rows");
    session.reach(&format!("{rows}/Increase"));
    let signed = session.control("signed");
    session.reach(&signed);
    session.page_of(VIEWER);
    session.press_on("switch-page", VIEWER);
    session.differences_page();
    assert_eq!(
        session.rows(),
        [
            "Wrap long lines. Off in Home Manager, On now",
            "Example settings: Rows. 2 rows in Home Manager, 3 rows now",
            "Example settings: Sign it. On in Home Manager, Off now",
            "Example text viewer. Off in Home Manager, On now",
        ]
    );
    let signed = format!("plugin-setting/{SETTINGS}/signed");
    session.undo(&signed);
    assert_eq!(session.row(&signed), None);
    assert_eq!(session.rows().len(), 3);
    let focused = session.focused();
    let next = format!("proofread-managed-undo/plugin/{VIEWER}");
    assert!(focused.contains(&next), "the next row: {focused}");
    session.act(|window, _| {
        let all = window.find(UNDO_ALL).bounds();
        let heading = window
            .find("proofread-settings-heading/Changed until restart")
            .bounds();
        assert!(all.left() > heading.right(), "{all:?} beside {heading:?}");
        let middle = heading.center().y;
        assert!(all.top() < middle && middle < all.bottom());
    });

    session.click(UNDO_ALL);
    session.until(|window| window.try_find(NONE).is_some());
    assert_eq!(session.status(VIEWER), PluginStatus::NotLoaded);
    assert_eq!(session.label(UNDO_ALL), None);
    assert_eq!(computer.preferences(), "");
    session.close();
    assert!(session.act(|window, _| visible(window, "proofread-review-title")));
    assert_eq!(session.act(|window, _| support::read_path(window)), place);
}

/// The committed `managed.json` holds every key there is, and the tests of
/// `proofread-preferences` see to that.
#[gpui_kit::test]
fn every_setting_there_is_can_be_listed(cx: &mut TestAppContext) {
    use proofread_preferences as keys;
    let all = include_str!("../../../../proofread-preferences/src/tests/managed.json");
    let mut all: Value = serde_json::from_str(all).expect("a document");
    let own = all.as_object_mut().expect("its keys");
    for of_the_document in ["version", "managed_by", "plugins"] {
        own.remove(of_the_document).expect("it is there");
    }
    let count = own.len();
    let computer = Computer::installed(&[]);
    computer.manage(all);
    let mut session = computer.start(cx);
    let view = session.view.clone();
    session.cx.update(|cx| {
        let preferences = view.read(cx).preferences().clone();
        preferences.update(cx, |it, cx| {
            it.set(&keys::THEME, &keys::Theme::Light, cx);
            it.set(&keys::INTERFACE_SIZE, &100, cx);
            it.set(&keys::CODE_FONT, &"Noto Sans Mono".to_owned(), cx);
            it.set(&keys::CODE_SIZE, &100, cx);
            it.set(&keys::WRAP_LINES, &true, cx);
            it.set(&keys::COVERAGE, &proofread_coverage::CoverageMode::Off, cx);
            it.set(&keys::UNCHANGED_LINES, &keys::UnchangedLines::Ten, cx);
            it.set(&keys::GENERATED_FILES, &vec!["dist/".to_owned()], cx);
            it.set(&keys::EDITOR, &Some(keys::EditorChoice::Zed), cx);
            it.set(&keys::EDITOR_COMMAND, &Some("ed {file}".to_owned()), cx);
            for language in ["rust", "typescript", "python", "go"] {
                let server = Some("/opt/server".to_owned());
                it.set(&keys::language_server(language), &server, cx);
            }
            it.set(&keys::CHECK_PULL_REQUESTS, &true, cx);
            it.set(&keys::FINISH_ON, &keys::FinishOn::GitHub, cx);
            it.set(&keys::HANDOFF_FORMAT, &Some("another".to_owned()), cx);
            it.set(&keys::HANDOFF_FOLDER, &"/srv".to_owned(), cx);
            it.set(&keys::NOTIFY_REVIEW_REQUESTS, &false, cx);
            it.set(&keys::NOTIFY_PULL_REQUEST, &false, cx);
            it.set(&keys::NOTIFY_BRANCH, &false, cx);
            it.set(&keys::NOTIFY_RUNS, &false, cx);
        });
    });
    session.differences_page();
    let rows = session.rows();
    assert_eq!(rows.len(), count, "{rows:?}");
}

#[gpui_kit::test]
fn the_page_fits_the_smallest_window_and_the_largest_interface(cx: &mut TestAppContext) {
    let computer = Computer::linking(String::new(), &[VIEWER_FOLDER]);
    let folder = computer.store(VIEWER_FOLDER);
    computer.manage(json!({
        "wrap_lines": false,
        "plugins": {VIEWER: {"folder": folder, "on": true}},
    }));
    let mut session = computer.start(cx);
    session.flip("wrap long lines", "wrap-lines");
    computer.manage(json!({
        "wrap_lines": false,
        "plugins": {VIEWER: {"folder": folder, "on": false}},
    }));
    session.refocus();
    session.close();
    let size = session.cx.update(|cx| proofread::min_window_size(cx));
    session.cx.simulate_window_resize(session.handle, size);
    for zooms in [0, 10] {
        for _ in 0..zooms {
            press(&mut session.cx, session.handle, "secondary-=");
        }
        // The title bar has no room for the palette's button.
        press(&mut session.cx, session.handle, "secondary-k");
        type_text(&mut session.cx, session.handle, "Settings: Home Manager");
        press(&mut session.cx, session.handle, "enter");
        session.until(|window| window.try_find(ABOUT).is_some());
        for (row, button) in [
            (
                "proofread-managed-row/wrap-lines".to_owned(),
                "proofread-managed-undo/wrap-lines".to_owned(),
            ),
            (
                format!("proofread-managed-waits/{VIEWER}"),
                format!("proofread-plugin-apply/{VIEWER}"),
            ),
        ] {
            session.scroll_to(&button);
            session.act(|window, _| {
                let pages = window.find("proofread-settings-pages").bounds();
                let row = window.find(row).bounds();
                let button = window.find(button).bounds();
                assert!(
                    row.left() > pages.left() && button.right() <= pages.right(),
                    "{zooms} zooms: {row:?} and {button:?} in {pages:?}"
                );
            });
        }
        session.close();
    }
}

#[gpui_kit::test]
fn undoing_a_switch_the_review_needs_asks_on_the_plugins_page(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = Computer {
        environment: Environment::new(github.url()),
    };
    computer.manage(json!({
        "wrap_lines": false,
        "plugins": {GITHUB_ID: {"on": false}},
    }));
    let mut session = computer.start(cx);
    session.page_of(GITHUB_ID);
    session.press_on("switch-page", GITHUB_ID);
    session.close();
    open_pull_request(&mut session.cx, session.handle);
    session.flip("wrap long lines", "wrap-lines");
    session.differences_page();
    session.click(UNDO_ALL);
    session.until(|window| window.try_find(QUESTION).is_some());
    assert_eq!(session.status(GITHUB_ID), PluginStatus::Loaded);
    session.click(CANCEL);
    session.differences_page();
    let switch = format!("plugin/{GITHUB_ID}");
    assert_eq!(
        session.row(&switch).as_deref(),
        Some("GitHub. Off in Home Manager, On now"),
        "only what needed no question was undone"
    );
    assert_eq!(session.rows().len(), 1);
    session.undo(&switch);
    session.click(CONFIRM);
    assert_eq!(session.status(GITHUB_ID), PluginStatus::NotLoaded);
}

#[gpui_kit::test]
fn the_page_comes_and_goes_with_the_file_and_says_when_it_cannot_be_read(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    let offers = |session: &mut Session, query: &'static str| {
        session.act(move |window, cx| support::command_label(window, cx, query, "setting/managed"))
    };
    assert_eq!(offers(&mut session, "Home Manager"), None);
    session.page_of(VIEWER);
    computer.manage(json!({"wrap_lines": false}));
    session.refocus();
    assert!(
        session.says("identity", VIEWER).is_some(),
        "the shown page stays"
    );
    session.differences_page();
    assert!(session.label(NONE).is_some());

    std::fs::write(computer.managed(), "{").expect("damage it");
    session.refocus();
    session.until(|window| window.try_find(FILE_PROBLEM).is_some());
    let problem = session.label(FILE_PROBLEM).expect("what is wrong");
    assert!(
        problem.starts_with("managed.json is not valid JSON")
            && problem.ends_with(" Its last good values are in use."),
        "{problem}"
    );
    assert!(
        session
            .label(ABOUT)
            .is_some_and(|about| about.starts_with("Home Manager sets some of your settings."))
    );
    let mut later = computer.start(cx);
    later.command("Settings: managed.json…", ABOUT);
    assert_eq!(
        later.label(ABOUT).as_deref(),
        Some(
            "Nothing in managed.json counts until it can be read. Your changes are saved as usual."
        )
    );
    assert_eq!(later.label(NONE), None);
    let problem = later.label(FILE_PROBLEM).expect("what is wrong");
    assert!(
        problem.ends_with(" Correct the file for its settings to count."),
        "{problem}"
    );

    std::fs::remove_file(computer.managed()).expect("remove it");
    session.refocus();
    session.until(|window| window.try_find(ABOUT).is_none());
    assert!(
        session.has("proofread-setting-field/theme"),
        "the first page"
    );
    session.page_of(VIEWER);
    assert!(session.says("identity", VIEWER).is_some());
}

#[gpui_kit::test]
fn a_read_only_preferences_json_has_the_page_too(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    computer.write_preferences(r#""wrap_lines": false"#);
    let file = support::preferences_beside(&computer.workspace());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).expect("close it");
    let mut session = computer.start(cx);
    session.flip("wrap long lines", "wrap-lines");
    session.flip(
        "check an open pull request for new commits",
        "check-pull-requests",
    );
    session.command("Settings: preferences.json…", ABOUT);
    assert_eq!(
        session.label(ABOUT).as_deref(),
        Some("preferences.json is read-only. What you change lasts until restart.")
    );
    session.until(|window| {
        window
            .try_find("proofread-managed-row/wrap-lines")
            .is_some()
    });
    assert_eq!(
        session.rows(),
        [
            "Wrap long lines. Off in preferences.json, On now",
            "Check an open pull request for new commits. On by default, Off now",
        ]
    );
    session.click(UNDO_ALL);
    assert_eq!(
        session.label(NONE).as_deref(),
        Some("Nothing differs from preferences.json.")
    );
}

#[gpui_kit::test]
fn the_search_finds_the_page_and_what_it_lists(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[VIEWER_FOLDER]);
    computer.manage(json!({"wrap_lines": false}));
    let mut session = computer.start(cx);
    session.flip("wrap long lines", "wrap-lines");
    session.close();
    session.act(|window, cx| support::run_command(window, cx, "Settings…"));
    type_text(&mut session.cx, session.handle, "in Home Manager, On now");
    session.until(|window| {
        window
            .try_find("proofread-managed-row/wrap-lines")
            .is_some()
    });
}

fn reading_the_secret(github: &GitHub) -> Computer {
    let computer = Computer::linking(github.url(), &[SETTINGS_FOLDER]);
    Computer {
        environment: computer.environment.with_bundled_changed(|bundled| {
            std::fs::remove_dir_all(bundled.join("markdown-handoff")).expect("one format");
        }),
    }
}

impl Computer {
    fn declare_secret(&self, path: &str) {
        let folder = self.store(SETTINGS_FOLDER);
        self.manage_plugin(
            SETTINGS,
            json!({"folder": folder, "secret_files": {API_KEY: path}}),
        );
    }
}

#[gpui_kit::test]
fn a_secret_from_a_file_is_used_and_followed_and_the_file_is_left_alone(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let computer = reading_the_secret(&github);
    let file = computer.root().join("decrypted");
    let path = file.display().to_string();
    std::fs::write(&file, format!("{SECRET}\n")).expect("a secret");
    computer.declare_secret(&path);
    let mut session = computer.start(cx);
    session.page_of(SETTINGS);
    let from = format!("Read from {path}, set by Home Manager.");
    assert_eq!(session.about(SETTINGS, API_KEY), from);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Set")
    );
    for part in ["set", "remove", "save"] {
        assert_eq!(session.secret_part(part, SETTINGS), None, "{part}");
    }
    assert!(!session.says_anywhere(SECRET));
    session.close();
    connect_account(&mut session.cx, &session.view, "github");
    open_pull_request(&mut session.cx, session.handle);
    write_line(&mut session.cx, session.handle, "Why is this here?");
    begin_handoff(&mut session.cx, session.handle);
    session.handoff_says(&format!("api_key: {} characters", SECRET.len()));

    std::fs::write(&file, "1234567").expect("another secret");
    session.refocus();
    session.handoff_says("api_key: 7 characters");
    std::fs::remove_file(&file).expect("it goes");
    session.refocus();
    session.handoff_says("api_key: none");
    session.page_of(SETTINGS);
    assert_eq!(
        session.problem(SETTINGS, API_KEY).as_deref(),
        Some("There is no such file.")
    );
    std::fs::write(&file, SECRET).expect("it comes back");
    session.look_again();
    session.press_on("open", SETTINGS);
    session.until(|_| true);
    assert_eq!(session.problem(SETTINGS, API_KEY), None);
    session.saved();
    assert_eq!(
        computer.files_with(SECRET),
        [file],
        "it is in no other file"
    );
}

#[gpui_kit::test]
fn a_secret_file_is_only_for_the_folder_that_is_declared(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(SETTINGS);
    session.saved();
    let file = computer.root().join("decrypted");
    std::fs::write(&file, SECRET).expect("a secret");
    let newer = computer.store("newer");
    copy_directory(&computer.store(SETTINGS_FOLDER), &newer);
    let declared = json!({"folder": newer, "secret_files": {API_KEY: file}});
    computer.manage_plugin(SETTINGS, declared);
    session.refocus();
    session.until(|_| true);
    assert_eq!(session.status(SETTINGS), PluginStatus::Loaded);
    session.page_of(SETTINGS);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );
    assert_eq!(
        session.secret_part("set", SETTINGS).as_deref(),
        Some("Set API key…")
    );
    assert_eq!(
        session.says("note-0", SETTINGS),
        Some(format!(
            "Home Manager approved the plugin in {}. This one is another, and you approved it.",
            newer.display()
        ))
    );

    let link = computer.folder(SETTINGS_FOLDER);
    std::fs::remove_file(&link).expect("the old link");
    symlink(&newer, &link).expect("the declared folder");
    session.look_again();
    session.page_of(SETTINGS);
    session.until(|_| true);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Set")
    );
    assert_eq!(session.secret_part("set", SETTINGS), None);
}

#[gpui_kit::test]
fn removing_a_plugin_does_not_name_a_secret_that_is_in_a_file(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[SETTINGS_FOLDER]);
    let file = computer.root().join("decrypted");
    std::fs::write(&file, SECRET).expect("a secret");
    computer.manage_plugin(SETTINGS, json!({"secret_files": {API_KEY: file}}));
    let mut session = computer.start(cx);
    session.approve(SETTINGS);
    session.page(SETTINGS);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Set")
    );
    session.reach(&format!("proofread-plugin-remove/{SETTINGS}"));
    session.until(|window| window.try_find(QUESTION).is_some());
    let asked = session.label(QUESTION).expect("the question");
    assert!(!asked.contains("secret"), "{asked}");
    session.reach(CONFIRM);
    session.until(|window| window.try_find("proofread-plugins-said").is_some());
    assert_eq!(std::fs::read_to_string(&file).expect("the file"), SECRET);
}

#[gpui_kit::test]
fn an_entered_secret_is_kept_beside_a_file_and_used_once_the_file_is_not_named(
    cx: &mut TestAppContext,
) {
    let computer = Computer::installed(&[SETTINGS_FOLDER]);
    let mut session = computer.start(cx);
    session.page_of(SETTINGS);
    session.enter_secret(SETTINGS, SECRET);
    session.close();
    session.page_of(SETTINGS);
    session.reach_secret("set", SETTINGS);
    computer.declare_secret("~/no-such-file-for-this-test");
    session.refocus();
    session.until(|_| true);
    assert_eq!(
        session.about(SETTINGS, API_KEY),
        "Read from ~/no-such-file-for-this-test, set by Home Manager. The one entered here before \
         is kept, and not used."
    );
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );
    assert_eq!(
        session.secret_part("save", SETTINGS),
        None,
        "the form closed"
    );
    computer.manage(json!({}));
    session.refocus();
    session.until(|_| true);
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Set")
    );
    assert_eq!(
        std::fs::read_to_string(computer.secret(SETTINGS)).expect("it"),
        SECRET
    );
}

#[gpui_kit::test]
fn what_is_no_path_is_refused_and_never_shown(cx: &mut TestAppContext) {
    for (written, why) in [
        (SECRET, "managed.json does not give its full path."),
        (
            "/nix/store/none/key",
            "It is in the Nix store, which every user of this computer can read, so it is not \
             used.",
        ),
    ] {
        let computer = Computer::installed(&[SETTINGS_FOLDER]);
        computer.declare_secret(written);
        let mut session = computer.start(cx);
        session.page_of(SETTINGS);
        assert_eq!(session.problem(SETTINGS, API_KEY).as_deref(), Some(why));
        assert!(!session.says_anywhere(SECRET));
    }
}

#[gpui_kit::test]
fn a_secrets_value_in_managed_json_is_said_to_be_unused(cx: &mut TestAppContext) {
    let computer = Computer::installed(&[SETTINGS_FOLDER]);
    computer.manage_plugin(SETTINGS, json!({"settings": {API_KEY: SECRET}}));
    let mut session = computer.start(cx);
    session.page_of(SETTINGS);
    assert_eq!(
        session.problem(SETTINGS, API_KEY).as_deref(),
        Some("managed.json holds a value for it, which is not used and not kept secret.")
    );
    assert_eq!(
        session.secret_part("state", SETTINGS).as_deref(),
        Some("Not set")
    );
    assert_eq!(session.secret_part("forget", SETTINGS), None);
    session.differences_page();
    assert!(session.rows().is_empty());
    assert!(!session.says_anywhere(SECRET));
}
