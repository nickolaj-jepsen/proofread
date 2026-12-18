use std::path::{Path, PathBuf};

use proofread_coverage::CoverageMode::{self, Automatic, Manual, Off};
use tempfile::TempDir;

use super::*;

struct Place(TempDir);

impl Place {
    fn new() -> Self {
        Self(TempDir::new().expect("a temporary directory"))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).expect("write a document");
    }

    fn prefer(&self, mode: &str) {
        self.write("preferences.json", &document(mode));
    }

    fn manage(&self, mode: &str) {
        self.write("managed.json", &document(mode));
    }

    fn saved(&self) -> Value {
        json(&self.path("preferences.json"))
    }

    fn files(&self) -> Files {
        Files::in_directory(self.0.path())
    }

    fn open(&self) -> Preferences {
        Preferences::open(Some(self.files()))
    }

    fn reload(&self, preferences: &mut Preferences) -> bool {
        preferences.reload(self.files().read())
    }
}

fn document(mode: &str) -> String {
    format!(r#"{{"version": 1, "coverage": "{mode}"}}"#)
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("a document")).expect("JSON")
}

fn save(preferences: &mut Preferences) -> Result<(), Problem> {
    let save = preferences.next_save().expect("something to save");
    preferences.finish_save(save.run())
}

fn choose(preferences: &mut Preferences, mode: CoverageMode) -> Result<(), Problem> {
    preferences.set(&COVERAGE, &mode);
    save(preferences)
}

fn difference(declared: &str, running: &str) -> Vec<Difference> {
    vec![Difference {
        key: "coverage",
        declared: declared.into(),
        running: running.into(),
    }]
}

#[test]
fn the_highest_layer_that_has_a_value_wins() {
    let place = Place::new();
    assert_eq!(place.open().get(&COVERAGE), Manual);
    place.prefer("automatic");
    assert_eq!(place.open().get(&COVERAGE), Automatic);
    place.manage("off");
    let mut preferences = place.open();
    assert_eq!(preferences.get(&COVERAGE), Off);
    preferences.set(&COVERAGE, &Manual);
    assert_eq!(preferences.get(&COVERAGE), Manual);
}

#[test]
fn a_value_its_key_does_not_accept_falls_to_the_layer_below() {
    let place = Place::new();
    place.prefer("automatic");
    for bad in [r#""sometimes""#, "null", "3"] {
        place.write(
            "managed.json",
            &format!(r#"{{"version": 1, "coverage": {bad}}}"#),
        );
        let preferences = place.open();
        assert_eq!(preferences.get(&COVERAGE), Automatic, "{bad}");
        assert!(!preferences.is_managed(&COVERAGE), "{bad}");
        assert_eq!(preferences.problems().count(), 0, "{bad}");
    }
    place.prefer("sometimes");
    assert_eq!(place.open().get(&COVERAGE), Manual);
}

#[test]
fn the_tool_that_manages_the_settings_may_give_its_name() {
    let place = Place::new();
    place.manage("off");
    assert_eq!(place.open().managed_by(), None);
    place.write(
        "managed.json",
        r#"{"version": 1, "managed_by": "Home Manager", "plugins": {}}"#,
    );
    assert_eq!(place.open().managed_by(), Some("Home Manager"));
}

#[test]
fn a_change_is_saved_beside_what_the_file_already_holds() {
    let place = Place::new();
    let mut preferences = place.open();
    choose(&mut preferences, Off).unwrap();
    assert_eq!(
        std::fs::read_to_string(place.path("preferences.json")).unwrap(),
        "{\n  \"version\": 1,\n  \"coverage\": \"off\"\n}\n"
    );

    place.write(
        "preferences.json",
        r#"{"later": [1, "x"], "version": 1, "coverage": "sometimes"}"#,
    );
    choose(&mut preferences, Automatic).unwrap();
    assert_eq!(
        std::fs::read_to_string(place.path("preferences.json"))
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        r#"{"later":[1,"x"],"version":1,"coverage":"automatic"}"#
    );
    assert!(preferences.differences().is_empty());
}

#[test]
fn a_value_is_in_use_before_it_is_saved_and_one_that_already_runs_is_not_saved() {
    let place = Place::new();
    let mut preferences = place.open();
    preferences.set(&COVERAGE, &Manual);
    assert!(!preferences.is_saving(), "the default is not a change");

    preferences.set(&COVERAGE, &Off);
    assert_eq!(preferences.get(&COVERAGE), Off);
    let first = preferences.next_save().expect("the first save");
    preferences.set(&COVERAGE, &Manual);
    assert_eq!(preferences.get(&COVERAGE), Manual);
    assert!(preferences.next_save().is_none(), "one save at a time");
    assert!(
        !place.reload(&mut preferences),
        "a file that is behind changes nothing"
    );
    preferences.finish_save(first.run()).unwrap();
    assert_eq!(preferences.get(&COVERAGE), Manual);
    assert!(preferences.is_saving());
    save(&mut preferences).unwrap();
    assert!(!preferences.is_saving());
    assert_eq!(place.saved()["coverage"], "manual");
}

#[test]
fn a_reset_takes_the_key_out_of_the_file() {
    let place = Place::new();
    place.write(
        "preferences.json",
        r#"{"version": 1, "coverage": "off", "later": true}"#,
    );
    let mut preferences = place.open();
    preferences.reset(&COVERAGE);
    assert_eq!(preferences.get(&COVERAGE), Manual);
    save(&mut preferences).unwrap();
    assert_eq!(
        place.saved(),
        serde_json::json!({"version": 1, "later": true})
    );
}

#[test]
fn a_reset_with_no_file_makes_none() {
    let place = Place::new();
    let mut preferences = place.open();
    preferences.reset(&COVERAGE);
    save(&mut preferences).unwrap();
    assert!(!place.path("preferences.json").exists());
}

#[test]
fn a_file_that_cannot_be_read_is_never_overwritten() {
    for (text, why) in [
        ("{ garbage", "is not valid JSON"),
        ("[]", "is not a JSON object"),
        (r#"{"coverage": "off"}"#, "has no version"),
        (r#"{"version": 2, "coverage": "off"}"#, "has version 2"),
    ] {
        let place = Place::new();
        let mut preferences = place.open();
        place.write("preferences.json", text);
        let problem = choose(&mut preferences, Automatic).expect_err(text);
        assert!(problem.to_string().contains(why), "{problem}");
        assert_eq!(problem.path(), place.path("preferences.json"));
        assert_eq!(
            std::fs::read_to_string(place.path("preferences.json")).unwrap(),
            text
        );
        assert_eq!(preferences.get(&COVERAGE), Manual, "the change is undone");
        assert!(!preferences.is_saving());
    }
}

#[cfg(unix)]
#[test]
fn a_save_goes_through_links_to_the_file_they_end_at() {
    let place = Place::new();
    std::fs::create_dir(place.path("dotfiles")).unwrap();
    place.write("dotfiles/real.json", &document("off"));
    std::os::unix::fs::symlink("real.json", place.path("dotfiles/second.json")).unwrap();
    std::os::unix::fs::symlink("dotfiles/second.json", place.path("preferences.json")).unwrap();
    let mut preferences = place.open();
    choose(&mut preferences, Automatic).unwrap();
    for link in ["preferences.json", "dotfiles/second.json"] {
        assert!(place.path(link).is_symlink(), "{link}");
    }
    assert!(!place.path("dotfiles/real.json").is_symlink());
    assert_eq!(
        json(&place.path("dotfiles/real.json"))["coverage"],
        "automatic"
    );
}

#[cfg(unix)]
#[test]
fn links_that_never_end_are_an_ordinary_error() {
    let place = Place::new();
    std::os::unix::fs::symlink("preferences.json", place.path("preferences.json")).unwrap();
    let mut preferences = place.open();
    assert!(choose(&mut preferences, Off).is_err());
    assert!(preferences.differences().is_empty());
}

#[cfg(unix)]
fn protect(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_change_the_file_does_not_take_lasts_until_restart() {
    let place = Place::new();
    place.prefer("off");
    for (protected, mode, restored) in [("preferences.json", 0o444, 0o644), ("", 0o555, 0o755)] {
        protect(&place.path(protected), mode);
        let mut preferences = place.open();
        choose(&mut preferences, Automatic).unwrap();
        assert_eq!(preferences.get(&COVERAGE), Automatic);
        assert_eq!(preferences.differences(), difference("off", "automatic"));
        assert_eq!(place.saved()["coverage"], "off");
        assert_eq!(place.open().get(&COVERAGE), Off, "a restart forgets it");

        assert!(!place.reload(&mut preferences), "the file says the same");
        preferences.set(&COVERAGE, &Off);
        assert!(!preferences.is_saving());
        assert!(preferences.differences().is_empty());

        choose(&mut preferences, Manual).unwrap();
        preferences.reset(&COVERAGE);
        assert!(!preferences.is_saving());
        assert_eq!(preferences.get(&COVERAGE), Off);

        choose(&mut preferences, Manual).unwrap();
        protect(&place.path(protected), restored);
        place.prefer("automatic");
        assert!(place.reload(&mut preferences));
        assert_eq!(preferences.get(&COVERAGE), Automatic, "the file wins");
        place.prefer("off");
    }
}

#[cfg(unix)]
#[test]
fn a_save_that_fails_brings_back_the_change_until_restart() {
    let place = Place::new();
    place.prefer("off");
    protect(&place.path("preferences.json"), 0o444);
    let mut preferences = place.open();
    choose(&mut preferences, Automatic).unwrap();
    protect(&place.path("preferences.json"), 0o644);
    place.write("preferences.json", "{ half an ed");
    place.reload(&mut preferences);

    preferences.set(&COVERAGE, &Manual);
    assert_eq!(preferences.get(&COVERAGE), Manual);
    assert!(preferences.differences().is_empty(), "it is to be saved");
    save(&mut preferences).expect_err("the file cannot be parsed");
    assert_eq!(preferences.get(&COVERAGE), Automatic);
    assert_eq!(preferences.differences(), difference("off", "automatic"));

    preferences.set(&COVERAGE, &Manual);
    preferences.reset(&COVERAGE);
    save(&mut preferences).expect_err("the file cannot be parsed");
    assert_eq!(preferences.get(&COVERAGE), Automatic);

    place.prefer("off");
    choose(&mut preferences, Manual).unwrap();
    assert_eq!(preferences.get(&COVERAGE), Manual);
    assert!(preferences.differences().is_empty());
    assert_eq!(place.saved()["coverage"], "manual");
}

#[cfg(unix)]
#[test]
fn the_last_of_two_quick_changes_to_a_read_only_file_runs() {
    let place = Place::new();
    place.prefer("off");
    protect(&place.path("preferences.json"), 0o444);
    let mut preferences = place.open();
    for (last, differs) in [(Manual, difference("off", "manual")), (Off, Vec::new())] {
        preferences.set(&COVERAGE, &Automatic);
        let first = preferences.next_save().expect("the first save");
        preferences.set(&COVERAGE, &last);
        preferences.finish_save(first.run()).unwrap();
        assert_eq!(preferences.get(&COVERAGE), last);
        save(&mut preferences).unwrap();
        assert_eq!(preferences.get(&COVERAGE), last);
        assert_eq!(preferences.differences(), differs);
    }
}

#[cfg(unix)]
#[test]
fn a_save_keeps_the_permissions_of_the_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let place = Place::new();
    place.write("real.json", &document("off"));
    protect(&place.path("real.json"), 0o600);
    std::os::unix::fs::symlink("real.json", place.path("preferences.json")).unwrap();
    choose(&mut place.open(), Automatic).unwrap();
    assert_eq!(place.saved()["coverage"], "automatic");
    let mode = std::fs::metadata(place.path("real.json")).unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn a_file_in_the_nix_store_makes_changes_last_until_restart() {
    let place = Place::new();
    std::os::unix::fs::symlink(
        "/nix/store/00000000000000000000000000000000-none/preferences.json",
        place.path("preferences.json"),
    )
    .unwrap();
    let mut preferences = place.open();
    choose(&mut preferences, Off).unwrap();
    assert_eq!(preferences.get(&COVERAGE), Off);
    assert_eq!(preferences.differences(), difference("manual", "off"));
    assert!(place.path("preferences.json").is_symlink());
}

#[test]
fn any_other_failure_is_returned_and_undoes_the_change() {
    let place = Place::new();
    place.write("file", "");
    let inside = Files::in_directory(&place.path("file"));
    let mut preferences = Preferences::open(Some(inside));
    let problem = choose(&mut preferences, Off).expect_err("a file is not a directory");
    assert!(problem.to_string().starts_with("preferences.json "));
    assert_eq!(preferences.get(&COVERAGE), Manual);
    assert!(preferences.differences().is_empty());
}

#[test]
fn a_save_keeps_what_another_process_saved_and_takes_it_up() {
    let place = Place::new();
    place.prefer("manual");
    let mut preferences = place.open();
    preferences.reset(&COVERAGE);
    let save = preferences.next_save().unwrap();
    place.write(
        "preferences.json",
        r#"{"version": 1, "coverage": "off", "later": 7}"#,
    );
    preferences.finish_save(save.run()).unwrap();
    assert_eq!(place.saved(), serde_json::json!({"version": 1, "later": 7}));
    assert!(!place.reload(&mut preferences));
}

#[test]
fn a_managed_setting_changes_until_restart_and_is_never_saved() {
    let place = Place::new();
    place.manage("off");
    let mut preferences = place.open();
    preferences.set(&COVERAGE, &Automatic);
    assert!(!preferences.is_saving());
    assert_eq!(preferences.get(&COVERAGE), Automatic);
    assert_eq!(preferences.differences(), difference("off", "automatic"));

    preferences.set(&COVERAGE, &Off);
    assert!(preferences.differences().is_empty());

    preferences.set(&COVERAGE, &Automatic);
    preferences.reset(&COVERAGE);
    assert_eq!(preferences.get(&COVERAGE), Off);
    assert!(preferences.differences().is_empty());
    preferences.reset(&COVERAGE);
    assert!(!preferences.is_saving());
    assert!(!place.path("preferences.json").exists());
    assert_eq!(json(&place.path("managed.json"))["coverage"], "off");
}

#[test]
fn a_change_stands_until_the_declaration_changes_or_goes() {
    for next in [Some("manual"), None] {
        let place = Place::new();
        place.manage("off");
        // The same value as was declared, so that only the layer tells them apart.
        place.prefer("off");
        let mut preferences = place.open();
        preferences.set(&COVERAGE, &Automatic);

        place.write(
            "managed.json",
            r#"{"coverage": "off", "managed_by": "Home Manager", "version": 1}"#,
        );
        assert!(place.reload(&mut preferences), "the tool gave its name");
        assert_eq!(preferences.get(&COVERAGE), Automatic);
        assert!(!place.reload(&mut preferences), "nothing changed");

        match next {
            Some(mode) => place.manage(mode),
            None => std::fs::remove_file(place.path("managed.json")).unwrap(),
        }
        assert!(place.reload(&mut preferences));
        assert_eq!(
            preferences.get(&COVERAGE),
            if next.is_some() { Manual } else { Off }
        );
        assert!(preferences.differences().is_empty());
    }
}

#[test]
fn a_document_that_does_not_parse_keeps_its_last_good_values() {
    let place = Place::new();
    place.manage("off");
    let mut preferences = place.open();
    preferences.set(&COVERAGE, &Automatic);
    place.write("managed.json", "{");
    place.write("preferences.json", "{");
    assert!(place.reload(&mut preferences));
    assert_eq!(preferences.get(&COVERAGE), Automatic);
    let problems: Vec<String> = preferences.problems().map(Problem::to_string).collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].starts_with("managed.json is not valid JSON"));
    assert!(problems[1].starts_with("preferences.json is not valid JSON"));
    preferences.reset(&COVERAGE);
    assert_eq!(preferences.get(&COVERAGE), Off);

    place.manage("off");
    std::fs::remove_file(place.path("preferences.json")).unwrap();
    assert!(place.reload(&mut preferences));
    assert_eq!(preferences.problems().count(), 0);
}

#[test]
fn without_files_a_change_lasts_until_restart() {
    let mut preferences = Preferences::open(None);
    preferences.set(&COVERAGE, &Off);
    assert!(!preferences.is_saving());
    assert_eq!(preferences.get(&COVERAGE), Off);
    preferences.reset(&COVERAGE);
    assert_eq!(preferences.get(&COVERAGE), Manual);
    assert!(!preferences.is_saving());
}
