use std::path::{Path, PathBuf};

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, Window};
use proofread_extensions::{PluginApproval, PluginStatus};
use proofread_github_standin::GitHub;

use crate::support;
use crate::support::Asked;
use crate::support::plugins::*;

#[path = "plugin_pages/declared.rs"]
mod declared;
#[path = "plugin_pages/in_use.rs"]
mod in_use;
#[path = "plugin_pages/managed.rs"]
mod managed;
#[path = "plugin_pages/secrets.rs"]
mod secrets;

const VIEWER: &str = "dev.proofread.example.text-viewer";
const VIEWER_FOLDER: &str = "text-viewer-plugin";
const NETWORK: &str = "dev.proofread.fixture.network";
const NETWORK_FOLDER: &str = "network-plugin";

/// One computer, on which Proofread is started more than once.
struct Computer {
    environment: Environment,
}

struct Session {
    cx: TestAppContext,
    handle: AnyWindowHandle,
    view: Entity<proofread::Proofread>,
}

impl Computer {
    fn with(fixtures: &[&str]) -> Self {
        let api = "http://127.0.0.1:9".to_owned();
        Self {
            environment: Environment::new(api).with_manual(fixtures),
        }
    }

    fn start(&self, cx: &TestAppContext) -> Session {
        let mut cx = cx.new_app();
        cx.executor().allow_parking();
        let (handle, view) = open(&mut cx, &self.environment);
        Session { cx, handle, view }
    }

    fn root(&self) -> &Path {
        self.environment.directory.path()
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.root().join("plugins").join(name)
    }

    fn data_of(&self, id: &str) -> PathBuf {
        self.root().join("data/gpui-shell/plugins").join(id)
    }

    fn approvals(&self) -> PathBuf {
        self.root().join("data/plugin-approvals.json")
    }

    fn workspace(&self) -> PathBuf {
        self.environment.state_dir().join("workspace.json")
    }

    fn preferences(&self) -> String {
        let file = support::preferences_beside(&self.workspace());
        std::fs::read_to_string(file).unwrap_or_default()
    }

    fn change_manifest(&self, folder: &str, change: impl FnOnce(&mut serde_json::Value)) {
        let path = self.folder(folder).join("gpui-shell.json");
        let text = std::fs::read_to_string(&path).expect("the manifest");
        let mut manifest = serde_json::from_str(&text).expect("a document");
        change(&mut manifest);
        std::fs::write(&path, manifest.to_string()).expect("change the manifest");
    }

    /// Nothing a plugin's code does before it is loaded, its data folder
    /// included.
    fn assert_never_ran(&self, session: &mut Session, id: &str) {
        assert_eq!(session.status(id), PluginStatus::NotLoaded);
        assert!(!self.data_of(id).exists(), "{id} was given a data folder");
    }
}

impl Session {
    fn act<T>(&mut self, act: impl FnOnce(&mut Window, &mut gpui_kit::App) -> T) -> T {
        let done = self
            .cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .expect("the window");
        self.cx.run_until_parked();
        self.cx
            .update_window(self.handle, |_, window, cx| window.render_frame(cx))
            .expect("the window");
        done
    }

    fn page(&mut self, id: &str) {
        self.act(|window, cx| support::open_plugin_page(window, cx, id));
    }

    fn plugins(&mut self) {
        self.act(|window, cx| support::run_command(window, cx, "Plugins…"));
    }

    fn close(&mut self) {
        self.act(support::close_settings);
    }

    fn click(&mut self, id: &str) {
        click(&mut self.cx, self.handle, id);
    }

    fn press_on(&mut self, button: &str, id: &str) {
        self.click(&format!("proofread-plugin-{button}/{id}"));
    }

    fn says(&mut self, part: &str, id: &str) -> Option<String> {
        self.act(|window, _| support::plugin_page_says(window, part, id))
    }

    fn label(&mut self, id: &str) -> Option<String> {
        self.act(|window, _| label_of(window, id))
    }

    fn until(&mut self, done: impl FnMut(&mut Window) -> bool) {
        settle_until(&mut self.cx, self.handle, done);
    }

    fn status(&mut self, id: &str) -> PluginStatus {
        let view = self.view.clone();
        self.cx
            .update(|cx| view.read(cx).extensions().read(cx).status(id))
    }

    fn approval(&mut self, id: &str) -> PluginApproval {
        let view = self.view.clone();
        self.cx
            .update(|cx| view.read(cx).extensions().read(cx).approval(id))
    }

    fn approve(&mut self, id: &str) {
        approve_plugin(&mut self.cx, self.handle, id);
        assert_eq!(self.status(id), PluginStatus::Loaded);
    }

    /// Every write has landed, as it has when the window has closed.
    fn saved(&mut self) {
        let view = self.view.clone();
        let is_saving = |cx: &mut TestAppContext| {
            cx.update(|cx| view.read(cx).extensions().read(cx).is_saving_approvals())
        };
        while is_saving(&mut self.cx) {
            self.cx.run_until_parked();
        }
    }
}

const QUESTION: &str = "proofread-plugin-question";
const CONFIRM: &str = "proofread-plugin-question-confirm";
const CANCEL: &str = "proofread-plugin-question-cancel";

#[gpui_kit::test]
fn an_approval_outlasts_a_restart_and_an_update_that_asks_for_nothing_new(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut first = computer.start(cx);
    first.approve(VIEWER);
    first.saved();

    computer.change_manifest(VIEWER_FOLDER, |manifest| {
        manifest["version"] = "0.2.0".into()
    });
    let mut second = computer.start(cx);
    assert_eq!(second.status(VIEWER), PluginStatus::Loaded);
    second.page(VIEWER);
    assert_eq!(second.says("grew", VIEWER), None);
    assert!(
        second
            .says("identity", VIEWER)
            .is_some_and(|words| words.ends_with("0.2.0"))
    );
}

#[gpui_kit::test]
fn an_update_that_asks_for_more_runs_and_says_so_until_it_is_seen(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut first = computer.start(cx);
    first.approve(VIEWER);
    first.saved();

    computer.change_manifest(VIEWER_FOLDER, |manifest| {
        manifest["version"] = "0.2.0".into();
        manifest["capabilities"]["network"] = serde_json::json!({"hosts": ["uploads.example.com"]});
    });
    let mut second = computer.start(cx);
    assert_eq!(second.status(VIEWER), PluginStatus::Loaded);
    second.plugins();
    let row = second.says("row", VIEWER).expect("its row");
    assert!(row.contains("asks for more than you approved"), "{row}");
    second.press_on("open", VIEWER);
    assert_eq!(
        second.says("grew", VIEWER).as_deref(),
        Some(
            "Version 0.2.0 asks for more than you approved. New: Connect to uploads.example.com. \
             It is running with these."
        )
    );

    // Not having looked does not settle it.
    let mut third = computer.start(cx);
    third.page(VIEWER);
    third.press_on("got-it", VIEWER);
    assert_eq!(third.says("grew", VIEWER), None);
    third.saved();

    let mut fourth = computer.start(cx);
    fourth.page(VIEWER);
    assert_eq!(fourth.says("grew", VIEWER), None);
    assert_eq!(
        fourth.approval(VIEWER),
        PluginApproval::Given {
            version: "0.2.0".to_owned(),
            new: Vec::new()
        }
    );
}

#[gpui_kit::test]
fn an_approved_id_in_another_folder_asks_again(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut first = computer.start(cx);
    first.approve(VIEWER);
    first.saved();
    std::fs::rename(computer.folder(VIEWER_FOLDER), computer.folder("elsewhere"))
        .expect("move the plugin");
    std::fs::remove_dir_all(computer.data_of(VIEWER)).ok();

    let mut second = computer.start(cx);
    computer.assert_never_ran(&mut second, VIEWER);
    second.page(VIEWER);
    let moved = second.says("moved", VIEWER).expect("why it asks again");
    assert!(
        moved.contains(&computer.folder(VIEWER_FOLDER).display().to_string()),
        "{moved}"
    );
    assert_eq!(
        second.says("state", VIEWER).as_deref(),
        Some("Example text viewer is waiting for your approval. It does not run.")
    );
}

/// What an earlier approval let run is not said to have never run.
fn runs_without_an_approval(session: &mut Session) {
    session.plugins();
    session.click("proofread-plugins-look-again");
    let strip = session.says("waiting", VIEWER).expect("that it asks again");
    assert_eq!(
        strip,
        "Example text viewer is waiting for your approval. It runs until you turn it off or \
         close Proofread."
    );
    session.press_on("review", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(
        session.says("state", VIEWER).as_deref(),
        Some(
            "Example text viewer is not approved any more. It runs until you turn it off or \
             close Proofread."
        )
    );
    assert_eq!(session.says("deny", VIEWER), None);
    session.press_on("switch-page", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::NotLoaded);
    assert_eq!(
        session.says("state", VIEWER).as_deref(),
        Some("Not approved. It does not run.")
    );
}

#[gpui_kit::test]
fn a_plugin_whose_approval_is_withdrawn_elsewhere_runs_on_and_can_be_turned_off(
    cx: &mut TestAppContext,
) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(VIEWER);
    session.saved();
    let none = "{\"version\": 1, \"plugins\": {}}";
    std::fs::write(computer.approvals(), none).expect("withdraw it elsewhere");
    runs_without_an_approval(&mut session);
}

#[gpui_kit::test]
fn a_plugin_that_runs_when_the_approvals_are_damaged_can_be_turned_off(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(VIEWER);
    session.saved();
    std::fs::write(computer.approvals(), "{").expect("damage the file");
    runs_without_an_approval(&mut session);
}

#[gpui_kit::test]
fn approving_grants_only_what_the_page_lists(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    session.page(VIEWER);
    computer.change_manifest(VIEWER_FOLDER, |manifest| {
        manifest["capabilities"]["network"] = serde_json::json!({"hosts": ["uploads.example.com"]});
    });
    session.press_on("approve", VIEWER);
    computer.assert_never_ran(&mut session, VIEWER);
    assert!(
        session
            .says("problem", VIEWER)
            .is_some_and(|why| why.starts_with("It has changed since this page showed it."))
    );
    assert!(
        session
            .says("requests", VIEWER)
            .is_some_and(|asks| asks.contains("uploads.example.com")),
        "what it asks for now is listed"
    );
    session.saved();
    assert!(!computer.approvals().exists());

    session.press_on("approve", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    session.saved();
    let approvals = std::fs::read_to_string(computer.approvals()).expect("the approvals");
    assert!(approvals.contains("uploads.example.com"), "{approvals}");
}

#[gpui_kit::test]
fn an_approved_plugin_that_is_repaired_waits_to_be_loaded(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut first = computer.start(cx);
    first.approve(VIEWER);
    first.saved();
    let manifest = computer.folder(VIEWER_FOLDER).join("gpui-shell.json");
    let whole = std::fs::read(&manifest).expect("the manifest");
    std::fs::write(&manifest, "{").expect("break it");

    let mut session = computer.start(cx);
    session.plugins();
    assert_eq!(session.says("row", VIEWER), None);
    std::fs::write(&manifest, whole).expect("repair it");
    session.click("proofread-plugins-look-again");
    assert_eq!(
        session.says("row", VIEWER).as_deref(),
        Some("Example text viewer. Not loaded yet")
    );
    session.press_on("switch-list", MARKDOWN_ID);
    session.press_on("switch-list", MARKDOWN_ID);
    assert_eq!(session.status(MARKDOWN_ID), PluginStatus::Loaded);
    assert_eq!(
        session.status(VIEWER),
        PluginStatus::NotLoaded,
        "another setting does not load it"
    );
    session.press_on("open", VIEWER);
    assert!(session.says("not-loaded", VIEWER).is_some());
    session.press_on("load", VIEWER);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    assert_eq!(session.says("not-loaded", VIEWER), None);
}

#[gpui_kit::test]
fn a_loaded_plugin_whose_manifest_breaks_says_why_and_can_be_removed(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(VIEWER);
    let folder = computer.folder(VIEWER_FOLDER);
    std::fs::write(folder.join("gpui-shell.json"), "{").expect("break it");
    session.page(VIEWER);
    session.close();
    session.plugins();
    session.click("proofread-plugins-look-again");
    session.reach(&format!("proofread-plugin-open/{VIEWER}"));
    let said = session.says("broken", VIEWER).expect("why");
    assert!(
        said.contains("not valid JSON") && said.ends_with("close Proofread."),
        "{said}"
    );
    assert_eq!(session.says("missing", VIEWER), None);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);

    session.press_on("remove", VIEWER);
    session.until(|window| window.try_find(CONFIRM).is_some());
    session.click(CONFIRM);
    session.until(|window| window.try_find("proofread-plugins-said").is_some());
    assert!(!folder.exists());
}

#[gpui_kit::test]
fn the_approval_is_of_the_folder_that_is_loaded_and_not_of_one_that_is_refused(
    cx: &mut TestAppContext,
) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let refused = computer.folder("a-newer-copy");
    copy_directory(&fixture(VIEWER_FOLDER), &refused);
    computer.change_manifest("a-newer-copy", |manifest| {
        manifest["shell-version"] = "99.0.0".into()
    });
    let mut first = computer.start(cx);
    first.plugins();
    let problem = first
        .label("proofread-plugin-folder-problem/0")
        .expect("that the first folder is refused");
    assert!(problem.contains("needs a newer Proofread"), "{problem}");
    first.close();
    first.approve(VIEWER);
    first.saved();
    let approvals = std::fs::read_to_string(computer.approvals()).expect("the approvals");
    // JSON doubles the separators of a Windows path.
    let used = computer.folder(VIEWER_FOLDER).display().to_string();
    let used = used.replace('\\', "\\\\");
    assert!(
        approvals.contains(&used) && !approvals.contains("a-newer-copy"),
        "{approvals}"
    );

    computer.change_manifest("a-newer-copy", |manifest| {
        manifest["shell-version"] = "1.0.0".into()
    });
    let mut second = computer.start(cx);
    assert_eq!(second.status(VIEWER), PluginStatus::NotLoaded);
}

#[gpui_kit::test]
fn the_id_of_a_bundled_plugin_that_cannot_be_loaded_is_not_free(cx: &mut TestAppContext) {
    let environment =
        Environment::new("http://127.0.0.1:9".to_owned()).with_bundled_changed(|bundled| {
            let manifest = bundled.join("markdown-handoff/gpui-shell.json");
            let text = std::fs::read_to_string(&manifest).expect("the manifest");
            let mut fields: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            fields["shell-version"] = "99.0.0".into();
            std::fs::write(&manifest, fields.to_string()).expect("break it");
        });
    let computer = Computer { environment };
    copy_directory(
        &bundled_plugins().join("markdown-handoff"),
        &computer.folder("mine"),
    );
    let mut session = computer.start(cx);
    session.plugins();
    assert_eq!(session.says("waiting", MARKDOWN_ID), None);
    assert_eq!(session.says("row", MARKDOWN_ID), None);
    assert!(
        session
            .label("proofread-plugin-folder-problem/1")
            .is_some_and(|words| words.contains("a plugin that comes with Proofread"))
    );
}

#[gpui_kit::test]
fn a_damaged_approvals_file_approves_nothing_is_said_and_stays_as_it_is(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let damaged = "{ \"version\": 1, \"plugins\": ";
    std::fs::create_dir_all(computer.root().join("data")).expect("the data folder");
    std::fs::write(computer.approvals(), damaged).expect("a damaged file");

    let mut session = computer.start(cx);
    computer.assert_never_ran(&mut session, VIEWER);
    session.plugins();
    let said = session
        .label("proofread-plugins-approvals")
        .expect("that it cannot be read");
    assert!(
        said.contains("plugin-approvals.json is not valid JSON")
            && said.contains("none of your approvals counts"),
        "{said}"
    );
    session.close();

    session.approve(VIEWER);
    session.saved();
    session.page(VIEWER);
    let said = session
        .says("not-kept", VIEWER)
        .expect("that it is not kept");
    assert!(
        said.ends_with("Your approval lasts until you close Proofread."),
        "{said}"
    );
    let found = std::fs::read_to_string(computer.approvals()).expect("the file");
    assert_eq!(found, damaged, "it is not overwritten");
}

#[gpui_kit::test]
fn a_plugin_that_is_off_stays_off_after_a_restart_and_stays_approved(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut first = computer.start(cx);
    first.approve(VIEWER);
    for id in [VIEWER, MARKDOWN_ID] {
        turn_off_plugin(&mut first.cx, first.handle, id, Asked::No);
    }
    first.saved();
    let saved = computer.preferences();
    assert!(
        saved.contains(VIEWER) && saved.contains("\"on\": false"),
        "{saved}"
    );

    let mut second = computer.start(cx);
    for id in [VIEWER, MARKDOWN_ID] {
        assert_eq!(second.status(id), PluginStatus::NotLoaded, "{id}");
    }
    assert_eq!(second.status(GITHUB_ID), PluginStatus::Loaded);
    second.approve(VIEWER);
    second.approve(MARKDOWN_ID);
}

#[gpui_kit::test]
fn a_switch_changed_in_the_file_applies_when_the_window_gets_the_focus(cx: &mut TestAppContext) {
    let computer = Computer::with(&[]);
    let mut session = computer.start(cx);
    let write = |values: &str| {
        support::write_preferences(&computer.workspace(), values);
    };
    write(&format!(
        "\"plugins\": {{\"{MARKDOWN_ID}\": {{\"on\": false}}}}"
    ));
    support::refocus(&mut session.cx, session.handle);
    session.until(|_| true);
    assert_eq!(session.status(MARKDOWN_ID), PluginStatus::NotLoaded);
    write("\"plugins\": {}");
    support::refocus(&mut session.cx, session.handle);
    session.until(|_| true);
    assert_eq!(session.status(MARKDOWN_ID), PluginStatus::Loaded);
}

#[gpui_kit::test]
fn waiting_and_denied_plugins_never_run(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER, NETWORK_FOLDER]);
    let mut session = computer.start(cx);
    session.plugins();
    let strip = session.says("waiting", NETWORK).expect("that it waits");
    assert_eq!(
        strip,
        "Network fixture is waiting for your approval. None of its code has run."
    );
    session.press_on("review", NETWORK);
    session.press_on("deny", NETWORK);
    session.close();
    session.plugins();
    assert_eq!(session.says("waiting", NETWORK), None, "it does not nag");
    session.click("proofread-plugins-look-again");
    for id in [VIEWER, NETWORK] {
        computer.assert_never_ran(&mut session, id);
    }
    session.saved();

    let mut again = computer.start(cx);
    for id in [VIEWER, NETWORK] {
        computer.assert_never_ran(&mut again, id);
    }
    again.plugins();
    assert_eq!(again.says("waiting", NETWORK), None, "nor after a restart");
    assert!(again.says("waiting", VIEWER).is_some());
    again.close();
    again.page(NETWORK);
    assert_eq!(
        again.says("state", NETWORK).as_deref(),
        Some("Not approved. None of its code has run.")
    );
}

#[gpui_kit::test]
fn a_plugin_whose_approval_is_withdrawn_stops_and_does_not_nag(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut first = computer.start(cx);
    first.approve(VIEWER);
    first.page(VIEWER);
    first.press_on("withdraw", VIEWER);
    assert_eq!(first.status(VIEWER), PluginStatus::NotLoaded);
    let words = Some("Not approved. It does not run.".to_owned());
    assert_eq!(first.says("state", VIEWER), words);
    first.saved();
    let mut second = computer.start(cx);
    assert_eq!(second.status(VIEWER), PluginStatus::NotLoaded);
    second.plugins();
    assert_eq!(second.says("waiting", VIEWER), None, "it does not nag");
    second.press_on("open", VIEWER);
    assert_eq!(second.says("state", VIEWER), words);
    assert_eq!(
        second.approval(VIEWER),
        PluginApproval::Waiting { approved_at: None }
    );
}

#[gpui_kit::test]
fn looking_again_finds_new_lost_and_changed_plugins_and_runs_none(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(VIEWER);
    copy_directory(&fixture(NETWORK_FOLDER), &computer.folder(NETWORK_FOLDER));
    session.page(VIEWER);
    assert_eq!(session.says("changed", VIEWER), None);
    session.close();

    session.plugins();
    assert_eq!(session.says("waiting", NETWORK), None);
    let found = "proofread-plugins-said";
    session.click("proofread-plugins-look-again");
    assert!(session.says("waiting", NETWORK).is_some());
    assert_eq!(session.says("row", NETWORK), None, "it is told of once");
    assert_eq!(
        session.label(found).as_deref(),
        Some("Found: Network fixture.")
    );
    session.click("proofread-plugins-look-again");
    assert_eq!(
        session.label(found).as_deref(),
        Some("Nothing new was found.")
    );
    computer.assert_never_ran(&mut session, NETWORK);

    computer.change_manifest(VIEWER_FOLDER, |manifest| {
        manifest["version"] = "0.2.0".into()
    });
    session.click("proofread-plugins-look-again");
    assert_eq!(
        session.label(found).as_deref(),
        Some("Changed: Example text viewer.")
    );
    session.reach(&format!("proofread-plugin-open/{VIEWER}"));
    assert_eq!(
        session.says("changed", VIEWER).as_deref(),
        Some(
            "Example text viewer has changed. Version 0.2.0 is in its folder. Version 0.1.0 runs."
        ),
        "it is offered, not done"
    );
    session.press_on("reload", VIEWER);
    assert_eq!(session.says("changed", VIEWER), None);
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
    session.close();

    // The page of the plugin after one that is lost stays on screen.
    session.page(VIEWER);
    std::fs::remove_dir_all(computer.folder(NETWORK_FOLDER)).expect("lose one");
    let view = session.view.clone();
    session.cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, cx| host.look_again(cx));
    });
    assert!(session.says("identity", VIEWER).is_some());
    session.close();

    std::fs::remove_dir_all(computer.folder(VIEWER_FOLDER)).expect("lose a loaded one");
    session.plugins();
    session.click("proofread-plugins-look-again");
    let row = session
        .says("row", VIEWER)
        .expect("a loaded one is still told of");
    assert!(row.contains("It is no longer in its folder."), "{row}");
    assert_eq!(session.says("waiting", NETWORK), None);
}

#[gpui_kit::test]
fn the_plugins_folder_is_made_and_opened_on_the_desktop(cx: &mut TestAppContext) {
    let computer = Computer::with(&[]);
    let folder = computer.root().join("plugins");
    assert!(!folder.exists());
    let mut session = computer.start(cx);
    session.plugins();
    session.click("proofread-plugins-open-folder");
    assert!(folder.is_dir());
}

#[gpui_kit::test]
fn removing_a_plugin_deletes_what_the_question_lists_and_nothing_else(cx: &mut TestAppContext) {
    let computer = Computer::with(&[VIEWER_FOLDER, NETWORK_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(VIEWER);
    let data = computer.data_of(VIEWER);
    std::fs::create_dir_all(&data).expect("its data");
    std::fs::write(data.join("kept.json"), vec![b' '; 1200]).expect("some data");
    let others = computer.data_of(NETWORK);
    std::fs::create_dir_all(&others).expect("another's data");
    turn_off_plugin(&mut session.cx, session.handle, VIEWER, Asked::No);
    session.approve(VIEWER);
    assert!(computer.preferences().contains(VIEWER));

    session.page(VIEWER);
    session.press_on("remove", VIEWER);
    session.until(|window| window.try_find(QUESTION).is_some());
    let asked = session.label(QUESTION).expect("the question");
    let folder = computer.folder(VIEWER_FOLDER);
    for part in [
        "Remove Example text viewer?".to_owned(),
        format!("Its folder, {}", folder.display()),
        "What it saved, 1.2 KB".to_owned(),
        "Your approval, and whether it is on".to_owned(),
    ] {
        assert!(asked.contains(&part), "{part} in {asked}");
    }
    session.click(CANCEL);
    assert_eq!(session.label(QUESTION), None);
    assert!(folder.is_dir() && data.is_dir());
    assert_eq!(session.status(VIEWER), PluginStatus::Loaded);

    session.press_on("remove", VIEWER);
    session.until(|window| window.try_find(CONFIRM).is_some());
    session.click(CONFIRM);
    session.until(|window| window.try_find("proofread-plugins-said").is_some());
    assert_eq!(
        session.label("proofread-plugins-said").as_deref(),
        Some("Example text viewer was removed."),
        "the list of plugins says it, as its page is gone"
    );
    assert!(!folder.exists() && !data.exists());
    assert!(computer.folder(NETWORK_FOLDER).is_dir() && others.is_dir());
    let approvals = std::fs::read_to_string(computer.approvals()).expect("the approvals");
    assert!(!approvals.contains(VIEWER), "{approvals}");
    assert!(!computer.preferences().contains(VIEWER));
    session.close();
    session.plugins();
    assert_eq!(session.label("proofread-plugins-said"), None, "said once");
}

#[gpui_kit::test]
fn a_plugin_that_never_ran_is_asked_about_by_its_name(cx: &mut TestAppContext) {
    let computer = Computer::with(&[NETWORK_FOLDER]);
    let mut session = computer.start(cx);
    session.page(NETWORK);
    session.reach(&format!("proofread-plugin-remove/{NETWORK}"));
    session.until(|window| window.try_find(QUESTION).is_some());
    let asked = session.label(QUESTION).expect("the question");
    assert!(asked.contains("Remove Network fixture?"), "{asked}");
}

#[gpui_kit::test]
fn removal_asks_nobody_who_has_gone_elsewhere_while_the_folder_was_looked_at(
    cx: &mut TestAppContext,
) {
    let computer = Computer::with(&[VIEWER_FOLDER]);
    let mut session = computer.start(cx);
    session.approve(VIEWER);
    session.page(VIEWER);
    let remove = format!("proofread-plugin-remove/{VIEWER}");
    session.act(|window, cx| {
        window.click(remove.clone(), cx);
        window.render_frame(cx);
        assert_eq!(
            support::plugin_page_says(window, "looking", VIEWER).as_deref(),
            Some("Looking at its folder…")
        );
        support::close_settings(window, cx);
    });
    session.until(|_| true);
    assert!(session.act(|window, _| window.try_find("proofread-settings-pages").is_none()));

    session.page(VIEWER);
    session.act(|window, cx| {
        window.click(remove.clone(), cx);
        window.render_frame(cx);
        let github = support::find_all_by_name(window, "GitHub");
        let listed = github.iter().find(|it| it.visible()).expect("its page");
        let center = listed.bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        window.render_frame(cx);
    });
    session.until(|_| true);
    assert!(session.says("identity", GITHUB_ID).is_some());
    assert_eq!(session.label(QUESTION), None);
}

#[cfg(unix)]
mod links_and_permissions {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn set_mode(path: &Path, mode: u32) {
        let permissions = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(path, permissions).expect("change the mode");
    }

    #[gpui_kit::test]
    fn removing_a_linked_folder_removes_the_link_alone(cx: &mut TestAppContext) {
        let computer = Computer::with(&[]);
        let target = computer.root().join("mine/viewer");
        copy_directory(&fixture(VIEWER_FOLDER), &target);
        let link = computer.folder("linked");
        std::fs::create_dir_all(computer.root().join("plugins")).expect("the plugins folder");
        symlink(&target, &link).expect("a link");

        let mut session = computer.start(cx);
        session.approve(VIEWER);
        session.page(VIEWER);
        session.press_on("remove", VIEWER);
        session.until(|window| window.try_find(QUESTION).is_some());
        let asked = session.label(QUESTION).expect("the question");
        assert!(
            asked.contains(&format!("The link {}", link.display())) && asked.contains("stays"),
            "{asked}"
        );
        session.click(CONFIRM);
        session.until(|window| window.try_find("proofread-plugins-said").is_some());
        assert!(link.symlink_metadata().is_err());
        assert!(target.join("main.js").is_file() && target.join("gpui-shell.json").is_file());
    }

    #[gpui_kit::test]
    fn a_write_protected_folder_is_refused_with_the_reason(cx: &mut TestAppContext) {
        let computer = Computer::with(&[VIEWER_FOLDER]);
        let folder = computer.folder(VIEWER_FOLDER);
        set_mode(&folder, 0o555);
        let mut session = computer.start(cx);
        session.approve(VIEWER);
        session.page(VIEWER);
        session.press_on("remove", VIEWER);
        let id = format!("proofread-plugin-problem/{VIEWER}");
        session.until(|window| window.try_find(id.clone()).is_some());
        assert_eq!(
            session.label(&id).as_deref(),
            Some("It cannot be removed here. Its folder is write-protected.")
        );
        assert_eq!(session.label(QUESTION), None);
        assert_eq!(session.status(VIEWER), PluginStatus::Loaded);
        set_mode(&folder, 0o755);
    }

    /// At the end of a page that does not fit the window.
    #[gpui_kit::test]
    fn what_is_said_of_a_removal_is_in_view_in_the_smallest_window(cx: &mut TestAppContext) {
        let computer = Computer::with(&[VIEWER_FOLDER]);
        let folder = computer.folder(VIEWER_FOLDER);
        set_mode(&folder, 0o555);
        let mut session = computer.start(cx);
        session.approve(VIEWER);
        let size = session.cx.update(|cx| proofread::min_window_size(cx));
        session.cx.simulate_window_resize(session.handle, size);
        session.page(VIEWER);
        let remove = format!("proofread-plugin-remove/{VIEWER}");
        session.act(|window, cx| {
            for _ in 0..40 {
                window.render_frame(cx);
                if window.find(remove.clone()).focused() == Some(true) {
                    return;
                }
                window.press("tab", cx);
            }
            panic!("the button is not reachable");
        });
        let is_seen = |session: &mut Session, id: &str| {
            session.until(|window| window.try_find(id.to_owned()).is_some());
            session.act(|window, _| {
                let pages = window.find("proofread-settings-pages").bounds();
                let said = window.find(id.to_owned()).bounds();
                assert!(
                    said.top() >= pages.top() && said.bottom() <= pages.bottom(),
                    "{id} at {said:?} in {pages:?}"
                );
            });
        };
        press(&mut session.cx, session.handle, "enter");
        is_seen(&mut session, &format!("proofread-plugin-problem/{VIEWER}"));

        set_mode(&folder, 0o755);
        press(&mut session.cx, session.handle, "enter");
        is_seen(&mut session, QUESTION);
        is_seen(&mut session, CONFIRM);
        assert_eq!(
            session.act(|window, _| window.find(CANCEL).focused()),
            Some(true)
        );
    }

    #[gpui_kit::test]
    fn what_could_not_be_removed_is_not_approved_though_that_could_not_be_saved(
        cx: &mut TestAppContext,
    ) {
        let computer = Computer::with(&[VIEWER_FOLDER]);
        let inside = computer.folder(VIEWER_FOLDER).join("locked");
        std::fs::create_dir_all(&inside).expect("a folder inside");
        std::fs::write(inside.join("file"), "x").expect("a file inside");
        set_mode(&inside, 0o555);
        let mut session = computer.start(cx);
        session.approve(VIEWER);
        session.saved();
        let data = computer.root().join("data");
        set_mode(&data, 0o555);
        session.page(VIEWER);
        session.press_on("remove", VIEWER);
        session.until(|window| window.try_find(CONFIRM).is_some());
        session.click(CONFIRM);
        session.saved();
        let approvals = std::fs::read_to_string(computer.approvals()).expect("the approvals");
        assert!(approvals.contains(VIEWER), "the file still approves it");
        assert!(matches!(
            session.approval(VIEWER),
            PluginApproval::Waiting { .. }
        ));
        session.close();
        session.plugins();
        let left = session
            .label("proofread-plugins-left")
            .expect("what is left");
        assert!(left.contains("Its approval: "), "{left}");
        session.press_on("switch-list", MARKDOWN_ID);
        session.click("proofread-plugins-look-again");
        assert_eq!(session.status(MARKDOWN_ID), PluginStatus::NotLoaded);
        assert_eq!(session.status(VIEWER), PluginStatus::NotLoaded);
        for folder in [&data, &inside] {
            set_mode(folder, 0o755);
        }
    }

    #[gpui_kit::test]
    fn a_removal_that_stops_halfway_says_what_is_left(cx: &mut TestAppContext) {
        let computer = Computer::with(&[VIEWER_FOLDER]);
        let inside = computer.folder(VIEWER_FOLDER).join("locked");
        std::fs::create_dir_all(&inside).expect("a folder inside");
        std::fs::write(inside.join("file"), "x").expect("a file inside");
        set_mode(&inside, 0o555);
        let mut session = computer.start(cx);
        session.approve(VIEWER);
        session.page(VIEWER);
        session.press_on("remove", VIEWER);
        session.until(|window| window.try_find(CONFIRM).is_some());
        session.click(CONFIRM);
        let view = session.view.clone();
        let left = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let host = view.read(cx).extensions().read(cx);
                host.removed().map(|removed| removed.left.clone())
            })
        };
        while left(&mut session.cx).is_none() {
            session.until(|_| true);
        }
        session.close();
        session.plugins();
        let said = session
            .label("proofread-plugins-left")
            .expect("what is left");
        assert!(
            said.contains(&computer.folder(VIEWER_FOLDER).display().to_string()),
            "{said}"
        );
        session.saved();
        assert_eq!(session.status(VIEWER), PluginStatus::NotLoaded);
        let approvals = std::fs::read_to_string(computer.approvals()).expect("the approvals");
        assert!(!approvals.contains(VIEWER), "what is left is not approved");
        set_mode(&inside, 0o755);
    }
}

#[gpui_kit::test]
fn every_plugin_is_found_in_the_palette_and_in_the_settings_search(cx: &mut TestAppContext) {
    let computer = Computer::with(&[NETWORK_FOLDER]);
    let mut session = computer.start(cx);
    for (id, name) in [
        (GITHUB_ID, "GitHub"),
        (MARKDOWN_ID, "Markdown handoff"),
        (NETWORK, "Network fixture"),
    ] {
        session.page(id);
        assert!(session.says("identity", id).is_some(), "{id}");
        session.close();
        let label = session
            .act(|window, cx| support::command_label(window, cx, name, &format!("plugin/{id}")));
        assert_eq!(label, Some(format!("Settings: {name} plugin…")));
    }
    session.act(|window, cx| support::run_command(window, cx, "Settings…"));
    type_text(&mut session.cx, session.handle, "api.example.com");
    session.until(|window| {
        window
            .try_find(format!("proofread-plugin-requests/{NETWORK}"))
            .is_some()
    });
}

#[gpui_kit::test]
fn the_words_keep_their_width_at_the_largest_interface(cx: &mut TestAppContext) {
    let computer = Computer::with(&[NETWORK_FOLDER]);
    let mut session = computer.start(cx);
    session.cx.simulate_window_resize(
        session.handle,
        gpui_kit::size(gpui_kit::px(640.), gpui_kit::px(480.)),
    );
    for _ in 0..10 {
        press(&mut session.cx, session.handle, "secondary-=");
    }
    // The title bar has no room for the palette's button.
    press(&mut session.cx, session.handle, "secondary-k");
    type_text(&mut session.cx, session.handle, "Plugins…");
    press(&mut session.cx, session.handle, "enter");
    session.act(|window, _| {
        let pages = window.find("proofread-settings-pages").bounds();
        let strip = window
            .find(format!("proofread-plugin-waiting/{NETWORK}"))
            .bounds();
        assert!(strip.right() <= pages.right(), "{strip:?} in {pages:?}");
        let button = window
            .find(format!("proofread-plugin-review/{NETWORK}"))
            .bounds();
        assert!(
            button.left() < strip.center().x && button.top() > strip.center().y,
            "the button stands below the words: {button:?} in {strip:?}"
        );
    });
}
