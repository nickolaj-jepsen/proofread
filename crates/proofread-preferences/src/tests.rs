use std::path::{Path, PathBuf};

use proofread_coverage::CoverageMode::{self, Automatic, Manual, Off};
use tempfile::TempDir;

#[cfg(unix)]
use serde_json::Map;

use super::*;
#[cfg(unix)]
use crate::keys::KEYS;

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

/// What a file says and what runs until restart instead of it.
fn difference(preferences: &Preferences) -> Option<(CoverageMode, CoverageMode)> {
    let standing = preferences.standing(&COVERAGE);
    let is_kept = standing.keeping == Keeping::Saved;
    (standing.changed && !is_kept).then(|| (standing.declared, preferences.get(&COVERAGE)))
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
        assert_eq!(
            preferences.standing(&COVERAGE).keeping,
            Keeping::Saved,
            "{bad}"
        );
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
    assert_eq!(difference(&preferences), None);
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
    assert_eq!(difference(&preferences), None);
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
        assert_eq!(difference(&preferences), Some((Off, Automatic)));
        assert_eq!(place.saved()["coverage"], "off");
        assert_eq!(place.open().get(&COVERAGE), Off, "a restart forgets it");

        assert!(!place.reload(&mut preferences), "the file says the same");
        preferences.set(&COVERAGE, &Off);
        assert!(!preferences.is_saving());
        assert_eq!(difference(&preferences), None);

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
    save(&mut preferences).expect_err("the file cannot be parsed");
    assert_eq!(preferences.get(&COVERAGE), Automatic);
    assert_eq!(difference(&preferences), Some((Off, Automatic)));

    preferences.set(&COVERAGE, &Manual);
    preferences.reset(&COVERAGE);
    save(&mut preferences).expect_err("the file cannot be parsed");
    assert_eq!(preferences.get(&COVERAGE), Automatic);

    place.prefer("off");
    choose(&mut preferences, Manual).unwrap();
    assert_eq!(preferences.get(&COVERAGE), Manual);
    assert_eq!(difference(&preferences), None);
    assert_eq!(place.saved()["coverage"], "manual");
}

#[cfg(unix)]
#[test]
fn the_last_of_two_quick_changes_to_a_read_only_file_runs() {
    let place = Place::new();
    place.prefer("off");
    protect(&place.path("preferences.json"), 0o444);
    let mut preferences = place.open();
    for (last, differs) in [(Manual, Some((Off, Manual))), (Off, None)] {
        preferences.set(&COVERAGE, &Automatic);
        let first = preferences.next_save().expect("the first save");
        preferences.set(&COVERAGE, &last);
        preferences.finish_save(first.run()).unwrap();
        assert_eq!(preferences.get(&COVERAGE), last);
        save(&mut preferences).unwrap();
        assert_eq!(preferences.get(&COVERAGE), last);
        assert_eq!(difference(&preferences), differs);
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
    assert_eq!(difference(&preferences), Some((Manual, Off)));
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
    assert_eq!(difference(&preferences), None);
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
    assert_eq!(difference(&preferences), Some((Off, Automatic)));

    preferences.set(&COVERAGE, &Off);
    assert_eq!(difference(&preferences), None);

    preferences.set(&COVERAGE, &Automatic);
    preferences.reset(&COVERAGE);
    assert_eq!(preferences.get(&COVERAGE), Off);
    assert_eq!(difference(&preferences), None);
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
        assert_eq!(difference(&preferences), None);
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

fn reads<T: PartialEq + std::fmt::Debug>(key: &Key<T>, accepted: &[(Value, T)], refused: &[Value]) {
    let place = Place::new();
    let written = |value: &Value| {
        let document = serde_json::json!({"version": 1, (key.name.to_string()): value});
        place.write("preferences.json", &document.to_string());
        place.open().get(key)
    };
    for (value, expected) in accepted {
        assert_eq!(written(value), *expected, "{}: {value}", key.name);
        assert_eq!(&(key.write)(expected), value, "{}", key.name);
    }
    for value in refused.iter().chain(&[Value::Null, serde_json::json!([])]) {
        assert_eq!(written(value), (key.default)(), "{}: {value}", key.name);
    }
}

#[test]
fn every_setting_reads_what_it_writes_and_refuses_the_rest() {
    use serde_json::json;
    reads(
        &THEME,
        &[
            (json!("system"), Theme::System),
            (json!("light"), Theme::Light),
            (json!("dark"), Theme::Dark),
        ],
        &[json!("Dark"), json!(true)],
    );
    let refused = [
        json!(79),
        json!(201),
        json!(-100),
        json!(100.5),
        json!("100"),
    ];
    reads(
        &INTERFACE_SIZE,
        &[(json!(80), 80), (json!(137), 137), (json!(200), 200)],
        &refused,
    );
    reads(
        &CODE_SIZE,
        &[(json!(80), 80), (json!(150), 150)],
        &[json!(79), json!(151), json!("80%")],
    );
    reads(
        &CODE_FONT,
        &[(json!("Fira Code"), "Fira Code".to_owned())],
        &[
            json!(""),
            json!("  "),
            json!("a\nb"),
            json!("x".repeat(5000)),
        ],
    );
    reads(
        &WRAP_LINES,
        &[(json!(true), true), (json!(false), false)],
        &[json!("false"), json!(0)],
    );
    reads(
        &UNCHANGED_LINES,
        &[
            (json!(3), UnchangedLines::Three),
            (json!(10), UnchangedLines::Ten),
            (json!(25), UnchangedLines::TwentyFive),
            (json!("whole_file"), UnchangedLines::WholeFile),
        ],
        &[json!(0), json!(2), json!(11), json!("3"), json!("all")],
    );
    reads(
        &GENERATED_FILES,
        &[
            (json!([]), Vec::new()),
            (
                json!(["dist/", "", "//", "!Cargo.lock"]),
                ["dist/", "", "//", "!Cargo.lock"].map(str::to_owned).into(),
            ),
        ],
        &[json!("dist/"), json!(["dist/", 3]), json!({"dist/": true})],
    );
    reads(
        &CHECK_PULL_REQUESTS,
        &[(json!(true), true), (json!(false), false)],
        &[json!("no")],
    );
    reads(
        &FINISH_ON,
        &[
            (json!("github"), FinishOn::GitHub),
            (json!("handoff"), FinishOn::Handoff),
        ],
        &[json!("gitlab")],
    );
    reads(
        &HANDOFF_FORMAT,
        &[(json!("markdown/plain"), Some("markdown/plain".to_owned()))],
        &[json!(""), json!(4)],
    );
    reads(
        &HANDOFF_FOLDER,
        &[(json!("~/handoffs"), "~/handoffs".to_owned())],
        &[json!(" ")],
    );
    for language in ["rust", "typescript", "python", "go"] {
        // A full path as this system writes one.
        let server = if cfg!(windows) {
            r"C:\a server\bin\it.exe"
        } else {
            "/opt/a server/bin/it"
        };
        reads(
            &language_server(language),
            &[(json!(server), Some(server.to_owned()))],
            &[
                json!(""),
                json!("rust-analyzer"),
                json!("./server"),
                json!("~/server"),
                json!("/a\nb"),
            ],
        );
    }
    for key in [
        &NOTIFY_REVIEW_REQUESTS,
        &NOTIFY_PULL_REQUEST,
        &NOTIFY_BRANCH,
        &NOTIFY_RUNS,
    ] {
        let values = [(json!(true), true), (json!(false), false)];
        reads(key, &values, &[json!("on"), json!(1)]);
        assert!(!Place::new().open().get(key), "nothing is sent unasked");
    }
}

#[test]
fn a_setting_tells_where_a_change_goes_and_what_a_reset_brings_back() {
    let standing = |keeping, declared, changed| Standing {
        keeping,
        declared,
        changed,
    };
    let place = Place::new();
    let mut preferences = place.open();
    assert_eq!(
        preferences.standing(&COVERAGE),
        standing(Keeping::Saved, Manual, false)
    );
    preferences.set(&COVERAGE, &Off);
    assert!(preferences.standing(&COVERAGE).changed, "before the save");
    save(&mut preferences).unwrap();
    assert_eq!(
        preferences.standing(&COVERAGE),
        standing(Keeping::Saved, Off, true)
    );

    place.manage("automatic");
    let mut preferences = place.open();
    assert_eq!(
        preferences.standing(&COVERAGE),
        standing(Keeping::Managed, Automatic, false)
    );
    preferences.set(&COVERAGE, &Manual);
    assert_eq!(
        preferences.standing(&COVERAGE),
        standing(Keeping::Managed, Automatic, true),
        "the default is a change here"
    );

    let mut preferences = Preferences::open(None);
    preferences.set(&COVERAGE, &Off);
    assert_eq!(
        preferences.standing(&COVERAGE),
        standing(Keeping::Nowhere, Manual, true)
    );
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_written_is_known_before_a_change() {
    let place = Place::new();
    place.prefer("automatic");
    protect(&place.path("preferences.json"), 0o444);
    let mut preferences = place.open();
    let standing = preferences.standing(&COVERAGE);
    assert_eq!(standing.keeping, Keeping::ReadOnly { declared: true });
    assert!(!standing.changed, "nothing to undo");
    assert_eq!(
        preferences.standing(&WRAP_LINES).keeping,
        Keeping::ReadOnly { declared: false }
    );
    choose(&mut preferences, Off).unwrap();
    assert!(preferences.standing(&COVERAGE).changed);

    protect(&place.path("preferences.json"), 0o644);
    place.reload(&mut preferences);
    assert_eq!(preferences.standing(&WRAP_LINES).keeping, Keeping::Saved);
}

#[test]
fn a_plugin_is_on_until_a_file_says_otherwise_and_managed_json_may() {
    let place = Place::new();
    let key = plugin_on("dev.example.on");
    assert!(place.open().get(&key));
    place.write(
        "preferences.json",
        r#"{"version": 1, "plugins": {"dev.example.on": {"on": false}}}"#,
    );
    assert!(!place.open().get(&key));
    place.write(
        "managed.json",
        r#"{"version": 1, "plugins": {"dev.example.on": {"on": true}}}"#,
    );
    let mut preferences = place.open();
    assert!(preferences.get(&key));
    assert_eq!(preferences.standing(&key).keeping, Keeping::Managed);
    preferences.set(&key, &false);
    assert!(!preferences.get(&key));
    assert!(preferences.next_save().is_none());
}

#[test]
fn a_plugin_is_saved_beside_everything_else_the_file_says_of_plugins() {
    let place = Place::new();
    place.write(
        "preferences.json",
        r#"{"version": 1, "plugins": {"a": {"theirs": 1, "on": "maybe"}, "b": 3, "c": {"on": false}}}"#,
    );
    let mut preferences = place.open();
    assert!(preferences.get(&plugin_on("a")));
    assert!(preferences.get(&plugin_on("b")));
    assert!(!preferences.get(&plugin_on("c")));
    for id in ["a", "b", "d.e"] {
        preferences.set(&plugin_on(id), &false);
    }
    save(&mut preferences).expect("saved");
    assert_eq!(
        place.saved(),
        serde_json::json!({"version": 1, "plugins": {
            "a": {"theirs": 1, "on": false},
            "b": {"on": false},
            "c": {"on": false},
            "d.e": {"on": false},
        }})
    );
    assert!(!place.open().get(&plugin_on("d.e")));

    for id in ["a", "b", "c", "d.e"] {
        preferences.reset(&plugin_on(id));
    }
    save(&mut preferences).expect("saved");
    assert_eq!(
        place.saved(),
        serde_json::json!({"version": 1, "plugins": {"a": {"theirs": 1}}})
    );
    assert!(place.open().get(&plugin_on("c")));
}

#[test]
fn a_reset_takes_out_what_held_only_the_plugins_switch() {
    let place = Place::new();
    let mut preferences = place.open();
    preferences.set(&plugin_on("a"), &false);
    save(&mut preferences).expect("saved");
    preferences.reset(&plugin_on("a"));
    save(&mut preferences).expect("saved");
    assert_eq!(place.saved(), serde_json::json!({"version": 1}));
}

const SETTINGS: &str = r#"{"version": 1, "settings": [
    {"key": "wrap", "type": "switch", "title": "Wrap"},
    {"key": "rows", "type": "number", "title": "Rows", "min": 1, "max": 9, "step": 1, "default": 3},
    {"key": "order", "type": "choice", "title": "Order", "default": "file",
     "options": [{"value": "file", "title": "File"}, {"value": "age", "title": "Age"}]},
    {"key": "note", "type": "text", "title": "Note"},
    {"key": "pass", "type": "secret", "title": "Pass"}
]}"#;

const PLUGIN: &str = "dev.example.settings";

impl Place {
    fn open_declared(&self) -> Preferences {
        let mut preferences = self.open();
        declare(&mut preferences, SETTINGS);
        preferences
    }

    fn write_plugin(&self, name: &str, settings: Value) {
        let document = serde_json::json!({
            "version": 1, "plugins": {PLUGIN: {"settings": settings}}
        });
        self.write(name, &document.to_string());
    }
}

fn declare(preferences: &mut Preferences, source: &str) {
    let declared = PluginSettings::parse(source);
    assert!(declared.problems().is_empty(), "{:?}", declared.problems());
    preferences.declare(BTreeMap::from([(PLUGIN.to_owned(), declared)]));
}

fn rows() -> Key<Option<f64>> {
    plugin_number(PLUGIN, "rows")
}

fn order() -> Key<Option<String>> {
    plugin_text(PLUGIN, "order")
}

#[test]
fn a_plugins_setting_goes_through_the_layers_like_any_other() {
    let place = Place::new();
    let mut preferences = place.open_declared();
    assert_eq!(preferences.get(&rows()), Some(3.0));
    assert!(!preferences.standing(&rows()).changed);
    preferences.set(&rows(), &Some(3.0));
    assert!(!preferences.is_saving(), "the default is not a change");
    preferences.set(&rows(), &Some(5.0));
    preferences.set(&plugin_switch(PLUGIN, "wrap"), &true);
    save(&mut preferences).expect("saved");
    assert_eq!(
        place.saved(),
        serde_json::json!({"version": 1, "plugins": {
            PLUGIN: {"settings": {"rows": 5, "wrap": true}}
        }})
    );
    assert_eq!(place.open_declared().get(&rows()), Some(5.0));

    place.write_plugin("managed.json", serde_json::json!({"rows": 7}));
    let mut managed = place.open_declared();
    assert_eq!(managed.get(&rows()), Some(7.0));
    assert_eq!(managed.standing(&rows()).keeping, Keeping::Managed);
    managed.set(&rows(), &Some(8.0));
    assert_eq!(managed.get(&rows()), Some(8.0));
    assert!(managed.next_save().is_none());
    assert_eq!(managed.standing(&rows()).declared, Some(7.0));
    assert!(managed.standing(&rows()).changed);

    preferences.reset(&rows());
    preferences.reset(&plugin_switch(PLUGIN, "wrap"));
    save(&mut preferences).expect("saved");
    assert_eq!(place.saved(), serde_json::json!({"version": 1}));
}

#[test]
fn a_value_the_plugin_does_not_accept_counts_as_not_set_and_stays_in_the_file() {
    let place = Place::new();
    let bad = serde_json::json!({
        "rows": 2.5, "order": "size", "wrap": "yes", "note": "fine", "pass": "typed here", "old": 1
    });
    place.write_plugin("preferences.json", bad.clone());
    let mut preferences = place.open_declared();
    assert_eq!(
        preferences.plugin_values(PLUGIN),
        BTreeMap::from([
            ("note".to_owned(), "fine".into()),
            ("order".to_owned(), "file".into()),
            ("rows".to_owned(), 3.into()),
            ("wrap".to_owned(), false.into()),
        ])
    );
    assert!(!preferences.standing(&order()).changed);
    preferences.set(&order(), &Some("age".to_owned()));
    save(&mut preferences).expect("saved");
    let mut now = bad;
    now["order"] = "age".into();
    assert_eq!(place.saved()["plugins"][PLUGIN]["settings"], now);

    place.write_plugin(
        "managed.json",
        serde_json::json!({"order": "size", "rows": 4}),
    );
    assert!(place.reload(&mut preferences));
    assert_eq!(preferences.get(&order()).as_deref(), Some("age"));
    assert_eq!(preferences.standing(&order()).keeping, Keeping::Saved);
    assert_eq!(preferences.get(&rows()), Some(4.0));
}

#[test]
fn a_value_outlasts_an_update_that_does_not_declare_it() {
    let place = Place::new();
    place.write_plugin("preferences.json", serde_json::json!({"rows": 5}));
    let mut preferences = place.open_declared();
    declare(&mut preferences, r#"{"version": 1}"#);
    assert_eq!(preferences.get(&rows()), None);
    preferences.set(&plugin_on(PLUGIN), &false);
    save(&mut preferences).expect("saved");
    declare(&mut preferences, SETTINGS);
    assert_eq!(preferences.get(&rows()), Some(5.0));
}

#[test]
fn a_removed_plugin_leaves_no_value_behind() {
    let place = Place::new();
    place.write_plugin("preferences.json", serde_json::json!({"rows": 5, "old": 1}));
    let mut preferences = place.open_declared();
    preferences.set(&order(), &Some("age".to_owned()));
    let during = preferences.next_save().expect("a save");
    preferences.forget_plugin_settings(PLUGIN);
    assert_eq!(preferences.get(&rows()), Some(3.0));
    assert_eq!(preferences.get(&order()).as_deref(), Some("file"));
    preferences.finish_save(during.run()).expect("saved");
    save(&mut preferences).expect("saved");
    assert_eq!(place.saved(), serde_json::json!({"version": 1}));
    preferences.forget_plugin_settings(PLUGIN);
    assert!(preferences.next_save().is_none(), "there is nothing left");
}

#[cfg(unix)]
#[test]
fn only_managed_json_says_where_a_plugin_and_its_secrets_come_from() {
    let place = Place::new();
    let said = |folder: &str| {
        serde_json::json!({"version": 1, "managed_by": " Home Manager ", "plugins": {
            PLUGIN: {"folder": folder, "on": false, "secret_files": {"pass": "~/pass", "bad": 3}},
            "dev.example.bare": {"on": true},
            "dev.example.odd": {"folder": ["/a"], "secret_files": "/a"},
        }})
        .to_string()
    };
    place.write("preferences.json", &said("/store/one"));
    assert!(place.open().declared_plugins().is_empty());

    place.write("managed.json", &said("/store/one"));
    let mut preferences = place.open_declared();
    let one = DeclaredPlugin {
        folder: Some("/store/one".into()),
        secret_files: BTreeMap::from([
            ("bad".to_owned(), String::new()),
            ("pass".to_owned(), "~/pass".to_owned()),
        ]),
    };
    let only = BTreeMap::from([(PLUGIN.to_owned(), one)]);
    assert_eq!(preferences.declared_plugins(), &only);
    assert_eq!(preferences.managed_by(), Some("Home Manager"));
    assert!(!preferences.get(&plugin_on(PLUGIN)));

    place.write("managed.json", "{");
    assert!(place.reload(&mut preferences));
    assert_eq!(preferences.declared_plugins(), &only, "the last good ones");

    place.write("managed.json", &said("store/one"));
    assert!(place.reload(&mut preferences));
    assert_eq!(preferences.declared_plugins()[PLUGIN].folder, None);
}

#[test]
fn it_is_known_whether_there_is_a_managed_json() {
    let place = Place::new();
    let mut preferences = place.open();
    assert!(!preferences.has_managed());
    place.write("managed.json", "{");
    assert!(place.reload(&mut preferences));
    assert!(preferences.has_managed() && preferences.managed_problem().is_some());
    place.write("managed.json", r#"{"version": 1}"#);
    assert!(place.reload(&mut preferences));
    assert!(preferences.has_managed() && preferences.managed_problem().is_none());
    std::fs::remove_file(place.path("managed.json")).unwrap();
    assert!(place.reload(&mut preferences));
    assert!(!preferences.has_managed());
}

#[test]
fn a_secrets_value_in_managed_json_does_not_count() {
    let place = Place::new();
    place.write_plugin("managed.json", serde_json::json!({"pass": "typed here"}));
    let preferences = place.open_declared();
    assert!(preferences.is_in_managed(PLUGIN, "pass"));
    assert!(!preferences.is_in_managed(PLUGIN, "rows"));
    assert!(!preferences.plugin_values(PLUGIN).contains_key("pass"));
    let standing = preferences.standing(&plugin_text(PLUGIN, "pass"));
    assert_eq!(standing.keeping, Keeping::Saved);
    assert_eq!(standing.declared, None);
}

/// `nix/check-home-manager.nix` holds the module to writing this document.
#[cfg(unix)]
#[test]
fn everything_the_home_manager_module_writes_is_taken_up() {
    let place = Place::new();
    place.write("managed.json", include_str!("tests/managed.json"));
    let mut preferences = place.open();
    assert_eq!(preferences.problems().count(), 0);
    assert_eq!(preferences.managed_by(), Some("Home Manager"));

    const ID: &str = "dev.proofread.example.settings";
    let declared = PluginSettings::parse(include_str!(
        "../../../fixtures/settings-plugin/proofread-plugin.json"
    ));
    preferences.declare(BTreeMap::from([(ID.to_owned(), declared.clone())]));
    let written = json(&place.path("managed.json"));
    let mut own = written.as_object().expect("a document").clone();
    for of_the_document in ["version", "managed_by", "plugins"] {
        own.remove(of_the_document).expect("it is written");
    }
    for key in KEYS {
        let value = own.remove(key.name()).expect("every setting is written");
        let name = Name::Own(key.name());
        assert_eq!(preferences.running(&name), Some(&value), "{name}");
        assert_ne!(value, key.default_value(), "{name} shows nothing");
    }
    assert!(own.is_empty(), "no key is unknown: {own:?}");

    let plugins = &written["plugins"];
    assert_eq!(plugins.as_object().map(Map::len), Some(2));
    assert!(preferences.get(&plugin_on("dev.proofread.github")));
    assert!(!preferences.get(&plugin_on(ID)));
    let plugin = &plugins[ID];
    let values = serde_json::to_value(preferences.plugin_values(ID)).expect("a document");
    assert_eq!(values, plugin["settings"]);
    let known = &preferences.declared_plugins()[ID];
    assert_eq!(known.folder, plugin["folder"].as_str().map(Into::into));
    let secrets = declared.settings().iter();
    let secrets = secrets.filter(|setting| *setting.kind() == SettingKind::Secret);
    for secret in secrets {
        let path = plugin["secret_files"][secret.key()].as_str();
        assert_eq!(
            known.secret_files.get(secret.key()).map(String::as_str),
            path
        );
        assert!(path.is_some());
    }
}
