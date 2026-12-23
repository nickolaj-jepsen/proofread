use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::client::Patience;
use crate::servers::Launch;
#[cfg(target_os = "linux")]
use crate::servers::Tool;
use crate::session::Times;
use crate::{
    Answer, Ask, Definition, Failure, Found, Isolation, Languages, Place, Progress, Question,
    Source, Stage, Tree,
};

mod fake;

use fake::{Fake, Says, found, location, span};

const DEFINITION: &str = "textDocument/definition";
const REFERENCES: &str = "textDocument/references";
const SYMBOLS: &str = "textDocument/documentSymbol";

/// Long enough for a loaded machine, and only waited for when a test fails.
const LONG: Duration = Duration::from_secs(60);

const MAIN: &str = "/// Greets.\n#[inline]\nfn greet(name: &str) {\n    say(name)\n}\n\nfn main() {\n    greet(\"𝄞\"); greet(\"b\");\n}\n\n#[cfg(test)]\nmod tests {\n    fn t() { super::greet(\"c\") }\n}\n";

type Change = Arc<Mutex<Box<dyn FnMut(&mut Launch) + Send>>>;

struct Bench {
    languages: Option<Languages>,
    fake: Fake,
    files: BTreeMap<String, String>,
    written: Arc<Mutex<Vec<PathBuf>>>,
    folder: TempDir,
}

fn quick() -> Times {
    Times {
        idle: LONG * 10,
        abandoned: LONG * 10,
        tool: LONG,
        patience: Patience {
            indexing: LONG,
            request: LONG,
            quiet: Duration::from_millis(20),
            first_sign: LONG,
            trouble: Duration::from_millis(50),
            goodbye: Duration::from_secs(5),
        },
    }
}

/// Without a sandbox, whatever this computer has.
fn bare() -> BTreeMap<OsString, OsString> {
    [("PATH".into(), "/nowhere".into())].into()
}

impl Bench {
    fn new(change: impl FnOnce(&mut Fake)) -> Self {
        Self::with(quick(), bare(), change, |_| {})
    }

    fn with(
        times: Times,
        environment: BTreeMap<OsString, OsString>,
        change: impl FnOnce(&mut Fake),
        launch: impl FnMut(&mut Launch) + Send + 'static,
    ) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let mut fake = Fake {
            folder: fs::canonicalize(folder.path()).unwrap().join("fake"),
            sleep: Some(found("sleep")),
            ..Fake::default()
        };
        fs::create_dir(&fake.folder).unwrap();
        change(&mut fake);
        let launch: Change = Arc::new(Mutex::new(Box::new(launch)));
        let languages = languages(folder.path(), &fake, times, environment, launch);
        Self {
            languages: Some(languages),
            fake,
            files: [("src/main.rs".to_owned(), MAIN.to_owned())].into(),
            written: Arc::default(),
            folder,
        }
    }

    fn languages(&self) -> &Languages {
        self.languages.as_ref().unwrap()
    }

    fn ask(&self, ask: &Ask) -> Progress {
        let (files, written) = (self.files.clone(), Arc::clone(&self.written));
        self.languages().ask(ask, move |tree| {
            written.lock().unwrap().push(tree.to_owned());
            assert_eq!(fs::read_dir(tree).unwrap().count(), 0);
            for (name, text) in files {
                let file = tree.join(name);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, text).unwrap();
            }
            Ok(())
        })
    }

    /// Asks until there is an answer, or none is to be had.
    fn finish(&self, ask: &Ask) -> Progress {
        until("an answer", || match self.ask(ask) {
            Progress::Working(_) => None,
            done => Some(done),
        })
    }

    fn definitions(&self, ask: &Ask) -> Vec<Definition> {
        match self.finish(ask) {
            Progress::Done {
                answer: Answer::Definitions(definitions),
                ..
            } => definitions,
            other => panic!("{other:?}"),
        }
    }

    fn uses(&self, ask: &Ask) -> (Vec<Found>, usize) {
        match self.finish(ask) {
            Progress::Done {
                answer: Answer::Uses { uses, left_out },
                ..
            } => (uses, left_out),
            other => panic!("{other:?}"),
        }
    }

    fn failure(&self, ask: &Ask) -> String {
        match self.finish(ask) {
            Progress::Failed(Failure::Other(why)) => why,
            other => panic!("{other:?}"),
        }
    }

    fn open_gate(&self, name: &str) {
        fs::write(self.fake.folder.join(name), "").unwrap();
    }

    fn trees(&self) -> Vec<PathBuf> {
        self.written.lock().unwrap().clone()
    }
}

fn languages(
    folder: &Path,
    fake: &Fake,
    times: Times,
    environment: BTreeMap<OsString, OsString>,
    change: Change,
) -> Languages {
    let fake = fake.clone();
    Languages::with(
        folder.join("cache"),
        environment,
        None,
        Box::new(move |_, _| {
            let mut launch = fake.launch();
            change.lock().unwrap()(&mut launch);
            Ok(launch)
        }),
        times,
    )
}

fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(start.elapsed() < LONG, "there was never {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn until_so(what: &str, mut check: impl FnMut() -> bool) {
    until(what, || check().then_some(()));
}

fn is_running(process: i32) -> bool {
    let process = rustix::process::Pid::from_raw(process).unwrap();
    rustix::process::test_kill_process(process).is_ok()
}

fn all_gone(fake: &Fake) -> bool {
    !fake.processes().into_iter().any(is_running)
}

fn at(path: &str, line: usize, column: usize) -> Place {
    Place {
        path: path.to_owned(),
        line,
        column,
    }
}

/// Of the first `greet` in `main`.
fn definition_in(tree: &str) -> Ask {
    Ask {
        tree: Tree {
            repository: "/home/me/project".to_owned(),
            id: tree.to_owned(),
        },
        question: Question::Definition(at("src/main.rs", 8, 4)),
        checkout: None,
        programs: BTreeMap::new(),
        isolation: Isolation::Preferred,
        first: Vec::new(),
    }
}

fn uses_in(tree: &str) -> Ask {
    Ask {
        question: Question::Uses(at("src/main.rs", 3, 3)),
        ..definition_in(tree)
    }
}

/// As rust-analyzer gives it, with the whole item.
fn linked() -> Value {
    json!([{
        "targetUri": "$TREE/src/main.rs",
        "targetRange": span(0, 0, 4, 1),
        "targetSelectionRange": span(2, 3, 2, 8),
    }])
}

fn knows_greet(fake: &mut Fake) {
    fake.answers.insert(DEFINITION.to_owned(), linked());
    let uses = json!([location("src/main.rs", 7, 4, 9)]);
    fake.answers.insert(REFERENCES.to_owned(), uses);
}

#[test]
fn a_definition_is_only_given_once_the_server_has_read_the_tree() {
    for (says, share) in [(Says::Status, None), (Says::Progress, Some(40))] {
        let bench = Bench::new(|fake| {
            knows_greet(fake);
            fake.says = says;
            fake.ready_with = Some("ready".to_owned());
        });
        let ask = definition_in("a");
        assert_eq!(bench.ask(&ask), Progress::Working(Stage::WritingFiles));
        until_so("a share", || {
            bench.fake.heard("textDocument/didOpen").len() == 1
                && bench.ask(&ask) == Progress::Working(Stage::Indexing(share))
        });
        assert_eq!(bench.fake.heard(DEFINITION).len(), 0);
        bench.open_gate("ready");

        let definitions = bench.definitions(&ask);
        assert_eq!(definitions.len(), 1);
        let Definition {
            found,
            first_line,
            excerpt,
        } = &definitions[0];
        assert_eq!(found.source, Source::Tree("src/main.rs".to_owned()));
        assert_eq!((found.line, *first_line), (3, 1));
        assert_eq!(&found.text[found.name.clone()], "greet");
        let shown: Vec<_> = MAIN.lines().take(5).collect();
        assert_eq!(*excerpt, shown);
        assert!(!found.is_test);
        assert_eq!(bench.fake.heard(DEFINITION).len(), 1);
    }
}

#[test]
fn a_server_that_never_says_it_is_ready_is_asked_with_a_word_of_warning() {
    let mut times = quick();
    times.patience.first_sign = Duration::from_millis(50);
    let bench = Bench::with(times, bare(), knows_greet, |launch| {
        launch.readiness = crate::servers::Readiness::Progress;
        launch.notes = vec!["Known.".to_owned()];
    });
    let Progress::Done { notes, .. } = bench.finish(&definition_in("a")) else {
        panic!();
    };
    assert_eq!(notes.len(), 2);
    assert!(notes[1].contains("may be missing"), "{}", notes[1]);
}

#[test]
fn code_that_could_not_be_loaded_is_told_of_and_not_waited_for() {
    let failing = |change: fn(&mut Fake)| {
        Bench::new(|fake| {
            knows_greet(fake);
            fake.says = Says::Progress;
            fake.load_failure = Some("go.mod requires go >= 1.99\n".to_owned());
            change(fake);
        })
    };
    let why = "sh could not load all of the code: go.mod requires go >= 1.99";
    let bench = failing(|_| {});
    for ask in [definition_in("a"), uses_in("a")] {
        let Progress::Done { notes, .. } = bench.finish(&ask) else {
            panic!();
        };
        assert_eq!(notes, [why]);
    }
    // What it says itself of a file it did not load tells nobody anything.
    let bench = failing(|fake| {
        let refused = json!({ "error": { "code": 0, "message": "no metadata" } });
        fake.answers.insert(DEFINITION.to_owned(), refused);
    });
    assert_eq!(bench.failure(&definition_in("a")), why);
}

#[test]
fn uses_that_have_to_do_with_a_shared_file_say_so() {
    let sharing = |shared: &'static str| {
        Bench::with(quick(), bare(), knows_greet, move |launch| {
            launch.shared = vec![shared.to_owned()];
        })
    };
    let notes = |bench: &Bench, ask: &Ask| match bench.finish(ask) {
        Progress::Done { notes, .. } => notes,
        other => panic!("{other:?}"),
    };
    let bench = sharing("src/common.rs");
    assert_eq!(notes(&bench, &uses_in("a")), Vec::<String>::new());
    let bench = sharing("src/main.rs");
    assert_eq!(notes(&bench, &definition_in("a")), Vec::<String>::new());
    let shared = notes(&bench, &uses_in("a"));
    assert!(
        matches!(&shared[..], [note] if note.contains(": src/main.rs.")),
        "{shared:?}"
    );

    // Neither where it is asked nor where it is used, but where it is defined.
    let mut bench = sharing("src/main.rs");
    let other = "fn t() { greet() }\n".to_owned();
    bench.files.insert("src/other.rs".to_owned(), other);
    let mut ask = uses_in("a");
    ask.question = Question::Uses(at("src/other.rs", 1, 9));
    bench.fake.answers.insert(REFERENCES.to_owned(), json!([]));
    let bench = Bench {
        languages: Some(languages(
            bench.folder.path(),
            &bench.fake,
            quick(),
            bare(),
            Arc::new(Mutex::new(Box::new(|launch: &mut Launch| {
                launch.shared = vec!["src/main.rs".to_owned()];
            }))),
        )),
        ..bench
    };
    assert_eq!(notes(&bench, &ask), shared);
}

#[test]
fn a_name_that_is_not_found_may_be_in_code_that_is_left_out() {
    let notes = |text: &str| {
        let mut bench = Bench::new(|fake| {
            fake.answers.insert(DEFINITION.to_owned(), json!([]));
        });
        bench
            .files
            .insert("src/main.rs".to_owned(), text.to_owned());
        match bench.finish(&definition_in("a")) {
            Progress::Done { notes, .. } => notes,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(notes(MAIN), Vec::<String>::new());
    assert_eq!(
        notes(&format!("{MAIN}#[cfg(windows)]\nfn a() {{}}\n")),
        ["Code for another platform or a feature that is off is not read."]
    );
}

#[test]
fn a_server_that_cannot_read_the_code_is_quoted() {
    let bench = Bench::new(|fake| fake.says = Says::TroubledStatus);
    let why = bench.failure(&definition_in("a"));
    assert!(why.contains("no project was found"), "{why}");
    until_so("an end", || all_gone(&bench.fake));
}

#[test]
fn a_server_is_told_what_it_was_prepared_with_and_what_it_is_asked() {
    let bench = Bench::new(|fake| {
        knows_greet(fake);
        fake.counts_bytes = true;
        fake.asks = vec![
            (
                "workspace/configuration".to_owned(),
                json!({ "items": [{ "section": "fake.deep" }, { "section": "other" }] }),
            ),
            ("client/registerCapability".to_owned(), json!({})),
            ("workspace/workspaceFolders".to_owned(), Value::Null),
            ("workspace/applyEdit".to_owned(), json!({})),
            ("something/else".to_owned(), json!({})),
        ];
    });
    let mut ask = definition_in("a");
    ask.question = Question::Definition(at("src/main.rs", 8, 19));
    bench.definitions(&ask);

    let replies = until("all replies", || {
        let replies: BTreeMap<_, _> = bench
            .fake
            .log()
            .into_iter()
            .filter_map(|line| {
                let id = line["heard"]["id"].as_str()?.to_owned();
                Some((id, line["heard"].clone()))
            })
            .collect();
        (replies.len() == 5).then_some(replies)
    });
    assert_eq!(replies["own-0"]["result"], json!([{ "x": 7 }, null]));
    assert_eq!(replies["own-1"]["result"], Value::Null);
    let tree = &replies["own-2"]["result"][0]["uri"];
    assert_eq!(replies["own-3"]["result"]["applied"], json!(false));
    assert_eq!(replies["own-4"]["error"]["code"], json!(-32601));

    let greeting = &bench.fake.heard("initialize")[0];
    assert_eq!(greeting["rootUri"], *tree);
    assert_eq!(greeting["initializationOptions"], json!({ "option": 1 }));
    assert_eq!(greeting["processId"], Value::Null);
    let opened = &bench.fake.heard("textDocument/didOpen")[0]["textDocument"];
    assert_eq!(opened["languageId"], "rust");
    assert_eq!(opened["text"], MAIN);
    let asked = &bench.fake.heard(DEFINITION)[0];
    assert_eq!(asked["position"], json!({ "line": 7, "character": 19 }));
}

#[test]
fn characters_beyond_the_first_plane_are_counted_as_the_server_does() {
    // `    greet("𝄞"); greet("b");`
    for (counts_bytes, from) in [(true, 19), (false, 17)] {
        let bench = Bench::new(|fake| {
            fake.counts_bytes = counts_bytes;
            let answer = location("src/main.rs", 7, from, from + 5);
            fake.answers.insert(DEFINITION.to_owned(), answer);
        });
        let mut ask = definition_in("a");
        ask.question = Question::Definition(at("src/main.rs", 8, 19));
        let found = bench.definitions(&ask).remove(0).found;
        assert_eq!(found.name, 19..24);
        assert_eq!(&found.text[found.name.clone()], "greet");
        let asked = &bench.fake.heard(DEFINITION)[0]["position"]["character"];
        assert_eq!(*asked, json!(from));
    }
}

#[test]
fn uses_are_sorted_and_counted_with_what_is_left_out() {
    let mut bench = Bench::new(|fake| {
        let outside = fake.folder.join("dep-1.0/src/lib.rs");
        fs::create_dir_all(outside.parent().unwrap()).unwrap();
        fs::write(&outside, "greet();\n").unwrap();
        fs::write(fake.folder.join("secret.rs"), "greet();\n").unwrap();
        let mut uses = vec![
            location(outside.to_str().unwrap(), 0, 0, 5),
            location("src/main.rs", 12, 20, 25),
            location("src/main.rs", 7, 4, 9),
            location("src/main.rs", 7, 17, 22),
            location("src/main.rs", 7, 4, 9),
            location("tests/a.rs", 0, 0, 5),
            location("many.rs", 9999, 0, 5),
            json!({ "uri": "bundled:///lib.rs", "range": span(0, 0, 0, 5) }),
            location("src/leads_out.rs", 0, 0, 5),
        ];
        uses.extend((0..600).map(|line| location("a_first.rs", line, 0, 5)));
        fake.answers.insert(REFERENCES.to_owned(), json!(uses));
    });
    bench
        .files
        .insert("a_first.rs".to_owned(), "greet();\n".repeat(490));
    bench
        .files
        .insert("tests/a.rs".to_owned(), "greet();\n".to_owned());
    let target = bench.fake.folder.join("secret.rs");
    let ask = uses_in("a");
    let files = bench.files.clone();
    bench.languages().ask(&ask, move |tree| {
        for (name, text) in files {
            let file = tree.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        std::os::unix::fs::symlink(target, tree.join("src/leads_out.rs")).unwrap();
        Ok(())
    });
    let (uses, left_out) = bench.uses(&ask);

    // Those on lines the first file does not have, the one in no file, the one
    // of a file that is not there and the one through a link.
    assert_eq!(left_out, 110 + 1 + 1 + 1);
    assert_eq!(uses.len(), 495);
    let last: Vec<_> = uses[490..]
        .iter()
        .map(|it| (it.source.clone(), it.line, it.name.clone(), it.is_test))
        .collect();
    let main = || Source::Tree("src/main.rs".to_owned());
    assert_eq!(last[0], (main(), 8, 4..9, false));
    assert_eq!((&last[1].0, last[1].1), (&main(), 8));
    assert_eq!(last[2], (main(), 13, 20..25, true));
    let test = Source::Tree("tests/a.rs".to_owned());
    assert_eq!(last[3], (test, 1, 0..5, true));
    let Source::Outside { label, .. } = &last[4].0 else {
        panic!("{last:?}");
    };
    assert!(label.ends_with("fake/dep-1.0/src/lib.rs"), "{label}");
    let asked = &bench.fake.heard(REFERENCES)[0];
    assert_eq!(asked["context"]["includeDeclaration"], json!(false));
}

#[test]
fn no_more_than_five_hundred_uses_are_listed() {
    let mut bench = Bench::new(|fake| {
        let uses: Vec<_> = (0..700).map(|line| location("a.rs", line, 0, 5)).collect();
        fake.answers.insert(REFERENCES.to_owned(), json!(uses));
    });
    bench
        .files
        .insert("a.rs".to_owned(), "greet();\n".repeat(700));
    let (uses, left_out) = bench.uses(&uses_in("a"));
    assert_eq!((uses.len(), left_out), (500, 200));
}

#[test]
fn uses_in_the_files_named_first_are_not_the_ones_left_out() {
    let mut bench = Bench::new(|fake| {
        let mut uses: Vec<_> = (0..600).map(|line| location("a.rs", line, 0, 5)).collect();
        uses.extend((0..20).map(|line| location("web/z.rs", line, 0, 5)));
        fake.answers.insert(REFERENCES.to_owned(), json!(uses));
    });
    for (name, count) in [("a.rs", 600), ("web/z.rs", 20)] {
        let text = "greet();\n".repeat(count);
        bench.files.insert(name.to_owned(), text);
    }
    let mut ask = uses_in("a");
    let in_z = |ask: &Ask| {
        let (uses, left_out) = bench.uses(ask);
        assert_eq!((uses.len(), left_out), (500, 120));
        let z = Source::Tree("web/z.rs".to_owned());
        uses.iter().filter(|found| found.source == z).count()
    };
    assert_eq!(in_z(&ask), 0);
    // Another review of the same revision.
    ask.first = vec!["gone.rs".to_owned(), "web/z.rs".to_owned()];
    assert_eq!(in_z(&ask), 20);
    ask.question = definition_in("a").question;
    bench.finish(&ask);
    ask.first = Vec::new();
    bench.finish(&ask);
    assert_eq!(bench.fake.heard(DEFINITION).len(), 1);
}

#[test]
fn a_file_that_a_link_leads_to_is_named_where_it_is() {
    let bench = Bench::new(|fake| {
        let uses = ["src/link.rs", "common/shared.rs", "linked/shared.rs"]
            .map(|path| location(path, 0, 3, 8));
        fake.answers.insert(DEFINITION.to_owned(), uses[0].clone());
        fake.answers.insert(REFERENCES.to_owned(), json!(uses));
    });
    let ask = |ask: &Ask| {
        bench.languages().ask(ask, |tree| {
            for folder in ["src", "common"] {
                fs::create_dir(tree.join(folder)).unwrap();
            }
            fs::write(tree.join("src/main.rs"), MAIN).unwrap();
            fs::write(tree.join("common/shared.rs"), "fn greet() {}\n").unwrap();
            let link = std::os::unix::fs::symlink::<&str, PathBuf>;
            link("../common/shared.rs", tree.join("src/link.rs")).unwrap();
            link("common", tree.join("linked")).map_err(|error| error.to_string())
        })
    };
    let shared = Source::Tree("common/shared.rs".to_owned());
    ask(&definition_in("a"));
    let definition = bench.definitions(&definition_in("a")).remove(0);
    assert_eq!(definition.found.source, shared);
    let (uses, left_out) = bench.uses(&uses_in("a"));
    assert_eq!((uses.len(), left_out), (1, 0));
    assert_eq!(uses[0].source, shared);
}

/// The server names `total` where it is imported only among its declarations.
fn imports_total(fake: &mut Fake) {
    let at = |path: &str, line: usize| {
        json!({
            "textDocument": { "uri": format!("$TREE/{path}") },
            "position": { "line": line },
        })
    };
    let definitions = [0, 1].map(|line| location("money.ts", line, 16, 21));
    let import = location("index.ts", 0, 9, 14);
    let uses = [location("index.ts", 1, 0, 5), location("index.ts", 2, 2, 7)];
    let mut all = uses.to_vec();
    all.push(import.clone());
    all.extend(definitions.clone());
    fake.cases = vec![
        (
            REFERENCES.to_owned(),
            json!({ "context": { "includeDeclaration": true } }),
            json!(all),
        ),
        // As in `{ total }`.
        (DEFINITION.to_owned(), at("index.ts", 2), json!([import])),
        // Each of two knows of itself alone.
        (
            DEFINITION.to_owned(),
            at("money.ts", 0),
            json!([definitions[0]]),
        ),
        (
            DEFINITION.to_owned(),
            at("money.ts", 1),
            json!([definitions[1]]),
        ),
    ];
    fake.answers
        .insert(DEFINITION.to_owned(), json!(definitions));
    fake.answers.insert(REFERENCES.to_owned(), json!(uses));
}

fn uses_of_total(change: impl FnOnce(&mut Fake), place: Place) -> Vec<(String, usize)> {
    let mut bench = Bench::new(|fake| {
        imports_total(fake);
        change(fake);
    });
    let declared = "export function total();\n".repeat(2);
    let used = "import { total } from \"./money\";\ntotal();\n{ total };\n";
    bench.files.insert("money.ts".to_owned(), declared);
    bench.files.insert("index.ts".to_owned(), used.to_owned());
    let mut ask = uses_in("a");
    ask.question = Question::Uses(place);
    let (uses, left_out) = bench.uses(&ask);
    assert_eq!(left_out, 0);
    let uses = uses.into_iter().map(|found| match found.source {
        Source::Tree(path) => (path, found.line),
        Source::Outside { label, .. } => panic!("{label}"),
    });
    uses.collect()
}

#[test]
fn an_import_is_a_use_and_a_definition_is_not() {
    let line = |line| ("index.ts".to_owned(), line);
    for place in [
        at("index.ts", 2, 0),
        at("index.ts", 3, 2),
        at("money.ts", 1, 16),
        at("money.ts", 2, 16),
    ] {
        let uses = uses_of_total(|_| {}, place.clone());
        assert_eq!(uses, [line(1), line(2), line(3)], "{place:?}");
    }
    // Some servers take it for a use when an import is asked about.
    let mistaken = |fake: &mut Fake| {
        let uses = fake.answers.get_mut(REFERENCES).unwrap();
        let definition = location("money.ts", 0, 16, 21);
        uses.as_array_mut().unwrap().push(definition);
    };
    let uses = uses_of_total(mistaken, at("index.ts", 1, 9));
    assert_eq!(uses, [line(1), line(2), line(3)]);
    // Without a definition nothing tells it from an import.
    for refusal in [
        json!([]),
        json!({ "error": { "code": 0, "message": "no" } }),
    ] {
        let refused = |fake: &mut Fake| {
            fake.cases.truncate(1);
            fake.answers.insert(DEFINITION.to_owned(), refusal);
        };
        let uses = uses_of_total(refused, at("index.ts", 2, 0));
        assert_eq!(uses, [line(2), line(3)]);
    }
}

#[test]
fn a_name_that_is_set_again_is_used_there() {
    let mut bench = Bench::new(|fake| {
        let places = [0, 1, 2].map(|line| location("a.py", line, 0, 4));
        fake.answers
            .insert(DEFINITION.to_owned(), json!(places[..2]));
        fake.answers
            .insert(REFERENCES.to_owned(), json!(places[1..]));
        let all = json!({ "context": { "includeDeclaration": true } });
        fake.cases = vec![(REFERENCES.to_owned(), all, json!(places))];
    });
    let text = "RATE = 1\nRATE = 2\nRATE\n".to_owned();
    bench.files.insert("a.py".to_owned(), text);
    let mut ask = uses_in("a");
    ask.question = Question::Uses(at("a.py", 3, 0));
    let (uses, _) = bench.uses(&ask);
    let lines: Vec<_> = uses.iter().map(|found| found.line).collect();
    assert_eq!(lines, [2, 3]);
}

#[test]
fn a_definition_named_without_its_extent_is_shown_with_it() {
    let symbols = json!([{
        "range": span(0, 0, 4, 1),
        "selectionRange": span(2, 3, 2, 8),
        "children": [],
    }]);
    for symbols in [symbols, json!([])] {
        let bench = Bench::new(|fake| {
            let answer = json!([location("src/main.rs", 2, 3, 8)]);
            fake.answers.insert(DEFINITION.to_owned(), answer);
            fake.answers.insert(SYMBOLS.to_owned(), symbols);
        });
        let definition = bench.definitions(&definition_in("a")).remove(0);
        assert_eq!(definition.found.line, 3);
        assert_eq!(definition.first_line, 1);
        assert_eq!(definition.excerpt.len(), 5);
    }
}

#[test]
fn a_long_definition_is_shown_with_its_name() {
    let mut bench = Bench::new(|fake| {
        fake.answers.insert(
            DEFINITION.to_owned(),
            json!([{
                "targetUri": "$TREE/long.rs",
                "targetRange": span(0, 0, 60, 1),
                "targetSelectionRange": span(30, 1203, 30, 1208),
            }, {
                "targetUri": "$TREE/gone.rs",
                "targetRange": span(0, 0, 60, 1),
                "targetSelectionRange": span(30, 3, 30, 8),
            }]),
        );
    });
    let docs = "/// Doc.\n".repeat(30);
    let text = format!(
        "{docs}{}fn greet() {{\n{}}}\n",
        " ".repeat(1200),
        "    a();\n".repeat(29)
    );
    bench.files.insert("long.rs".to_owned(), text);
    let Progress::Done {
        answer: Answer::Definitions(definitions),
        notes,
    } = bench.finish(&definition_in("a"))
    else {
        panic!();
    };
    let [definition] = &definitions[..] else {
        panic!("{definitions:?}");
    };
    let Found {
        line, name, text, ..
    } = &definition.found;
    assert_eq!((*line, definition.excerpt.len()), (31, 15));
    assert_eq!(&text[name.clone()], "greet");
    assert!(text.len() <= 400);
    assert_eq!(definition.excerpt[line - definition.first_line], *text);
    assert!(notes[0].contains("not shown"), "{notes:?}");
}

#[test]
fn a_definition_is_shown_with_the_comment_above_it() {
    let shown = |path: &str, above: &str, line: usize| {
        let mut bench = Bench::new(|fake| {
            let answer = location(path, line, 5, 10);
            fake.answers.insert(DEFINITION.to_owned(), answer);
        });
        let text = format!("{above}func greet() {{\n\tsay()\n}}\n");
        bench.files.insert(path.to_owned(), text);
        let definition = bench.definitions(&definition_in("a")).remove(0);
        let at = definition.found.line - definition.first_line;
        assert_eq!(definition.excerpt[at], definition.found.text);
        (definition.first_line, definition.excerpt.len())
    };
    let above = "// Old.\n\n// Greets\n// all.\n";
    assert_eq!(shown("a.go", above, 4), (3, 5));
    let above = "a() /* no */\n/** Greets\n\n all. */\n// ok\n";
    assert_eq!(shown("a.ts", above, 5), (2, 7));
    let above = "a() /* no\n so */\n";
    assert_eq!(shown("a.ts", above, 2), (3, 3));
    let above = "a = 1 # no\n# Greets.\n@once\n";
    assert_eq!(shown("a.py", above, 3), (2, 5));
    // The nearest of a long one.
    assert_eq!(shown("a.go", &"// More.\n".repeat(30), 30), (19, 15));
}

#[test]
fn a_server_that_is_not_done_yet_is_asked_again() {
    let bench = Bench::new(|fake| {
        knows_greet(fake);
        fake.modified = 3;
    });
    assert_eq!(bench.definitions(&definition_in("a")).len(), 1);
    assert_eq!(bench.fake.heard(DEFINITION).len(), 4);
}

#[test]
fn answers_may_come_in_another_order_than_the_questions() {
    let bench = Bench::new(|fake| {
        knows_greet(fake);
        fake.after = Some((DEFINITION.to_owned(), REFERENCES.to_owned()));
    });
    let (definition, uses) = (definition_in("a"), uses_in("a"));
    until_so("the first question", || {
        bench.ask(&definition);
        bench.fake.heard(DEFINITION).len() == 1
    });
    assert_eq!(bench.uses(&uses).0.len(), 1);
    assert_eq!(bench.definitions(&definition).len(), 1);
    assert_eq!(bench.trees().len(), 1);
    assert_eq!(bench.fake.heard("initialize").len(), 1);
}

#[test]
fn what_is_answered_is_kept_and_what_is_refused_is_asked_again() {
    let bench = Bench::new(|fake| {
        knows_greet(fake);
        let refused = json!({ "error": { "code": -32603, "message": "no\nluck" } });
        fake.answers.insert(REFERENCES.to_owned(), refused);
    });
    let (definition, uses) = (definition_in("a"), uses_in("a"));
    let first = bench.definitions(&definition);
    assert_eq!(bench.definitions(&definition), first);
    assert_eq!(bench.fake.heard(DEFINITION).len(), 1);
    for _ in 0..2 {
        let why = bench.failure(&uses);
        assert!(why.ends_with("could not answer: no luck"), "{why}");
    }
    assert_eq!(bench.fake.heard(REFERENCES).len(), 2);
    assert_eq!(bench.fake.heard("initialize").len(), 1);
}

#[test]
fn a_server_that_breaks_is_quoted_and_started_again_when_asked_again() {
    let bench = Bench::new(|fake| {
        knows_greet(fake);
        fake.crashes_on = Some(DEFINITION.to_owned());
        fake.crashes_once = true;
    });
    let ask = definition_in("a");
    let why = bench.failure(&ask);
    assert!(why.contains("stopped") && why.contains("it broke"), "{why}");
    assert!(!why.contains('\u{1b}'));
    assert_eq!(bench.definitions(&ask).len(), 1);
    assert_eq!(bench.fake.heard("initialize").len(), 2);
}

#[test]
fn a_server_that_does_not_answer_is_ended_with_all_it_started() {
    for method in [DEFINITION, "initialize"] {
        let mut times = quick();
        times.patience.request = Duration::from_millis(100);
        times.patience.indexing = Duration::from_secs(3);
        let bench = Bench::with(
            times,
            bare(),
            |fake| {
                knows_greet(fake);
                fake.is_silent_on = Some(method.to_owned());
            },
            |_| {},
        );
        let why = bench.failure(&definition_in("a"));
        assert!(why.contains("did not answer within"), "{why}");
        until_so("an end", || all_gone(&bench.fake));
    }
}

#[test]
fn a_server_that_talks_nonsense_is_ended() {
    let bench = Bench::new(|fake| fake.writes_nonsense = true);
    let why = bench.failure(&definition_in("a"));
    assert!(why.contains("not the language server protocol"), "{why}");
    until_so("an end", || all_gone(&bench.fake));
}

#[test]
fn full_pipes_on_both_sides_do_not_stop_anything() {
    let mut bench = Bench::new(|fake| {
        knows_greet(fake);
        fake.writes_much = true;
    });
    let much = format!("{MAIN}{}", "// much\n".repeat(200_000));
    bench.files.insert("src/main.rs".to_owned(), much);
    assert_eq!(bench.definitions(&definition_in("a")).len(), 1);
}

#[test]
fn a_program_that_is_not_there_is_named() {
    let bench = Bench::with(
        quick(),
        bare(),
        |_| {},
        |launch| {
            launch.program = "/nowhere/some-server".into();
        },
    );
    let why = bench.failure(&definition_in("a"));
    assert!(why.starts_with("some-server could not be started"), "{why}");
}

#[test]
fn files_that_could_not_be_written_are_written_again() {
    let bench = Bench::new(knows_greet);
    let ask = definition_in("a");
    let why = until("a failure", || {
        let progress = bench.languages().ask(&ask, |tree| {
            fs::write(tree.join("half"), "").unwrap();
            Err("The disk is full.".to_owned())
        });
        match progress {
            Progress::Working(_) => None,
            done => Some(done),
        }
    });
    let full = Failure::Other("The disk is full.".to_owned());
    assert_eq!(why, Progress::Failed(full));
    assert_eq!(bench.definitions(&ask).len(), 1);
}

#[test]
fn a_failure_that_nobody_came_for_is_no_answer_later() {
    let mut times = quick();
    times.abandoned = Duration::from_millis(300);
    let bench = Bench::with(times, bare(), knows_greet, |_| {});
    let ask = definition_in("a");
    let (tell, told) = std::sync::mpsc::channel::<PathBuf>();
    let (go_on, goes_on) = std::sync::mpsc::channel::<()>();
    let goes_on = Arc::new(Mutex::new(goes_on));
    let tree = until("a copy", || {
        let (tell, goes_on) = (tell.clone(), Arc::clone(&goes_on));
        bench.languages().ask(&ask, move |tree| {
            tell.send(tree.to_owned()).unwrap();
            goes_on.lock().unwrap().recv().unwrap();
            Err("The disk is full.".to_owned())
        });
        told.try_recv().ok()
    });
    go_on.send(()).unwrap();
    until_so("its end", || !tree.exists());
    std::thread::sleep(times.abandoned);
    assert_eq!(bench.ask(&ask), Progress::Working(Stage::WritingFiles));
    assert_eq!(bench.definitions(&ask).len(), 1);
}

#[test]
fn a_question_about_no_code_is_refused_at_once() {
    let bench = Bench::new(|_| {});
    let mut ask = definition_in("a");
    for (path, line) in [("README.md", 1), ("src/gone.rs", 1), ("../a.rs", 1)] {
        ask.question = Question::Definition(at(path, line, 0));
        bench.failure(&ask);
    }
    ask.question = Question::Definition(at("src/main.rs", 900, 0));
    let why = bench.failure(&ask);
    assert!(why.contains("no line 900"), "{why}");
    assert!(bench.fake.heard(DEFINITION).is_empty());
}

#[test]
fn languages_of_one_revision_share_its_copy() {
    let mut bench = Bench::new(knows_greet);
    bench.files.insert("a.ts".to_owned(), "greet()".to_owned());
    let rust = definition_in("a");
    let mut script = definition_in("a");
    script.question = Question::Definition(at("a.ts", 1, 0));
    bench.ask(&rust);
    bench.definitions(&script);
    bench.definitions(&rust);
    assert_eq!(bench.trees().len(), 1);
    assert_eq!(bench.fake.heard("initialize").len(), 2);
}

#[test]
fn a_server_ends_a_while_after_its_last_question() {
    let mut times = quick();
    times.idle = Duration::from_millis(200);
    let bench = Bench::with(times, bare(), knows_greet, |_| {});
    let ask = definition_in("a");
    bench.definitions(&ask);
    let tree = bench.trees().remove(0);
    // While it is asked it stays, whatever time goes by.
    let start = Instant::now();
    while start.elapsed() < times.idle * 2 {
        bench.definitions(&ask);
        std::thread::sleep(Duration::from_millis(1));
    }
    until_so("an end", || all_gone(&bench.fake) && !tree.exists());
    assert_eq!(bench.fake.heard("shutdown").len(), bench.trees().len());
    // Its number is free a moment after its files are gone.
    until_so("a copy at the same place", || {
        bench.definitions(&ask);
        let is_there = bench.trees().last() == Some(&tree);
        bench.languages().stop("/home/me/project");
        is_there
    });
}

#[test]
fn the_server_asked_longest_ago_makes_room_for_a_third() {
    let bench = Bench::new(knows_greet);
    bench.definitions(&definition_in("a"));
    bench.definitions(&definition_in("b"));
    let (first, second) = (bench.trees()[0].clone(), bench.trees()[1].clone());
    let of_two = bench.fake.processes();
    bench.definitions(&definition_in("a"));
    bench.definitions(&definition_in("c"));
    // The second had to be gone before the third could start.
    let running: Vec<_> = of_two.iter().map(|it| is_running(*it)).collect();
    assert_eq!(running, [true, true, false, false]);
    until_so("its copy gone", || !second.exists());
    assert!(first.exists());
    bench.definitions(&definition_in("a"));
    assert_eq!(bench.fake.heard("initialize").len(), 3);
}

#[test]
fn a_third_waits_for_two_that_are_waited_for() {
    let bench = Bench::new(|fake| {
        knows_greet(fake);
        fake.ready_with = Some("ready".to_owned());
    });
    let asks = ["a", "b", "c"].map(definition_in);
    until_so("two servers", || {
        bench.ask(&asks[0]);
        bench.ask(&asks[1]);
        bench.fake.heard("textDocument/didOpen").len() == 2
    });
    until_so("a third that waits", || {
        bench.ask(&asks[2]) == Progress::Working(Stage::Starting)
    });
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(bench.fake.heard("initialize").len(), 2);
    assert_eq!(bench.trees().len(), 2, "its files can wait too");
    bench.open_gate("ready");
    for ask in &asks {
        bench.definitions(ask);
    }
    assert_eq!(bench.fake.heard("initialize").len(), 3);
}

#[test]
fn one_that_nobody_comes_back_for_makes_room() {
    let mut times = quick();
    times.abandoned = Duration::from_millis(300);
    let bench = Bench::with(
        times,
        bare(),
        |fake| {
            knows_greet(fake);
            fake.ready_with = Some("ready".to_owned());
        },
        |_| {},
    );
    let asks = ["a", "b", "c"].map(definition_in);
    until_so("two servers", || {
        bench.ask(&asks[0]);
        bench.ask(&asks[1]);
        bench.fake.heard("initialize").len() == 2
    });
    until_so("a third server", || {
        bench.ask(&asks[2]);
        bench.fake.heard("initialize").len() == 3
    });
    bench.open_gate("ready");
    bench.definitions(&asks[2]);
}

#[test]
fn nothing_is_written_for_one_that_nobody_waits_for_any_more() {
    let mut times = quick();
    times.abandoned = Duration::ZERO;
    let bench = Bench::with(times, bare(), knows_greet, |_| {});
    bench.ask(&definition_in("a"));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(bench.trees(), Vec::<PathBuf>::new());
}

#[test]
fn the_servers_of_one_repository_can_be_stopped() {
    let bench = Bench::new(knows_greet);
    let first = definition_in("a");
    let mut second = definition_in("a");
    second.tree.repository = "/home/me/other".to_owned();
    bench.definitions(&first);
    bench.definitions(&second);
    let processes = bench.fake.processes();
    bench.languages().stop("/home/me/project");
    until_so("an end", || !processes[..2].iter().copied().any(is_running));
    until_so("its copy gone", || !bench.trees()[0].exists());
    assert_eq!(bench.fake.heard("shutdown").len(), 1);
    assert!(processes[2..].iter().copied().all(is_running));
    assert!(bench.trees()[1].exists());
    bench.definitions(&first);
}

#[test]
fn a_server_that_is_slow_to_end_is_not_waited_for_at_the_last() {
    let mut times = quick();
    times.patience.goodbye = LONG * 2;
    let silent = |fake: &mut Fake| {
        knows_greet(fake);
        fake.is_silent_on = Some("shutdown".to_owned());
    };
    let mut bench = Bench::with(times, bare(), silent, |_| {});
    bench.definitions(&definition_in("a"));
    bench.languages().stop("/home/me/project");
    until_so("a goodbye", || !bench.fake.heard("shutdown").is_empty());
    drop(bench.languages.take());
    until_so("an end", || {
        all_gone(&bench.fake) && !bench.trees()[0].exists()
    });
}

#[test]
fn nothing_is_left_of_the_last_clone() {
    let mut bench = Bench::new(|fake| {
        knows_greet(fake);
        fake.ready_with = Some("ready".to_owned());
    });
    let clone = bench.languages().clone();
    bench.ask(&definition_in("a"));
    until_so("a server", || {
        bench.fake.heard("textDocument/didOpen").len() == 1
    });
    assert_eq!(bench.fake.processes().len(), 2);
    drop(clone);
    assert!(!all_gone(&bench.fake));
    drop(bench.languages.take());
    until_so("an end", || {
        all_gone(&bench.fake) && !bench.trees()[0].exists()
    });
}

#[test]
fn two_proofreads_do_not_touch_each_others_copies() {
    let mut bench = Bench::new(knows_greet);
    let ask = definition_in("a");
    bench.definitions(&ask);
    let change: Change = Arc::new(Mutex::new(Box::new(|_: &mut Launch| {})));
    let second = languages(bench.folder.path(), &bench.fake, quick(), bare(), change);
    let first = bench.languages.replace(second);
    bench.definitions(&ask);
    let trees = bench.trees();
    assert_ne!(trees[0], trees[1]);
    drop(first);
    assert!(trees[1].join("src/main.rs").exists());
    bench.languages = None;
    until_so("no copies", || !trees[1].exists());
}

#[test]
fn a_dependency_is_read_only_from_a_folder_that_was_named() {
    let folder = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(folder.path()).unwrap();
    let dependency = folder.join("dep");
    fs::create_dir_all(&dependency).unwrap();
    fs::write(dependency.join("lib.rs"), "fn a() {}").unwrap();
    fs::write(dependency.join("large.rs"), "a".repeat(600 * 1024)).unwrap();
    fs::write(dependency.join("binary.rs"), [0xff, 0xfe]).unwrap();
    fs::write(folder.join("secret"), "s").unwrap();
    std::os::unix::fs::symlink(folder.join("secret"), dependency.join("link.rs")).unwrap();
    let named = dependency.clone();
    let bench = Bench::with(
        quick(),
        bare(),
        |fake| {
            let answer = location(dependency.join("lib.rs").to_str().unwrap(), 0, 3, 4);
            fake.answers.insert(DEFINITION.to_owned(), answer);
        },
        move |launch| launch.outside = vec![(named.clone(), "dep 1.0".to_owned())],
    );
    let source = |name: &str| Source::Outside {
        label: name.to_owned(),
        path: dependency.join(name),
    };
    let read = |source: &Source| bench.languages().read_outside(source);
    assert!(read(&source("lib.rs")).is_err());
    let found = bench.definitions(&definition_in("a")).remove(0).found;
    let Source::Outside { label, .. } = &found.source else {
        panic!("{found:?}");
    };
    assert_eq!(label, "dep 1.0/lib.rs");
    assert_eq!(read(&found.source).as_deref(), Ok("fn a() {}"));
    for name in [
        "large.rs",
        "binary.rs",
        "link.rs",
        "gone.rs",
        "../secret",
        ".",
    ] {
        assert!(read(&source(name)).is_err(), "{name}");
    }
    assert!(read(&Source::Tree("src/main.rs".to_owned())).is_err());
    // Also after the server is gone.
    bench.languages().stop("/home/me/project");
    assert!(read(&found.source).is_ok());
}

#[test]
fn a_file_at_home_that_no_server_needs_is_not_shown() {
    let home = tempfile::tempdir().unwrap();
    let secret = home.path().join("secret.rs");
    fs::write(&secret, "secret").unwrap();
    let mut environment = bare();
    for (home, count) in [(home.path(), 0), (Path::new("/nowhere"), 1)] {
        environment.insert("HOME".into(), home.into());
        let bench = Bench::with(
            quick(),
            environment.clone(),
            |fake| {
                let answer = location(secret.to_str().unwrap(), 0, 0, 6);
                fake.answers.insert(DEFINITION.to_owned(), answer);
            },
            |_| {},
        );
        assert_eq!(bench.definitions(&definition_in("a")).len(), count);
    }
}

#[test]
fn code_that_needs_a_sandbox_is_not_read_without_one() {
    let bench = Bench::new(knows_greet);
    let mut ask = definition_in("a");
    ask.isolation = Isolation::Required;
    assert_eq!(bench.finish(&ask), Progress::Failed(Failure::NoSandbox));
    assert!(bench.trees().is_empty());
}

/// The environment of this test with a home of its own, when there is a sandbox.
#[cfg(target_os = "linux")]
fn sheltered(home: &Path) -> Option<BTreeMap<OsString, OsString>> {
    let mut environment: BTreeMap<_, _> = [
        ("PATH".into(), std::env::var_os("PATH").unwrap()),
        ("HOME".into(), home.into()),
        ("SECRET_TOKEN".into(), "hush".into()),
        ("SSH_AUTH_SOCK".into(), "/run/agent".into()),
    ]
    .into();
    if crate::sandbox::Sandbox::find(&environment, None).is_some() {
        return Some(environment);
    }
    eprintln!("SKIPPED: bwrap is not installed, or does not work here");
    environment.clear();
    None
}

#[cfg(target_os = "linux")]
#[test]
fn the_sandbox_that_was_chosen_comes_before_the_one_on_the_path() {
    use crate::sandbox::Sandbox;
    let home = tempfile::tempdir().unwrap();
    let Some(environment) = sheltered(home.path()) else {
        return;
    };
    let program = |environment: &_, chosen: &Path| {
        Sandbox::find(environment, Some(chosen.as_os_str())).map(|it| it.program().to_owned())
    };
    let installed = Sandbox::find(&environment, None);
    let installed = installed.unwrap().program().to_owned();
    let chosen = home.path().join("another name");
    std::os::unix::fs::symlink(&installed, &chosen).unwrap();
    assert_eq!(program(&environment, &chosen), Some(chosen.clone()));
    assert_eq!(program(&BTreeMap::new(), &chosen), Some(chosen));
    // Neither is a full path to a program that does it.
    for useless in ["bwrap", "/bin/sh", "/nowhere/bwrap"] {
        let found = program(&environment, Path::new(useless));
        assert_eq!(found.as_ref(), Some(&installed), "{useless}");
        assert_eq!(program(&BTreeMap::new(), Path::new(useless)), None);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_sandbox_hides_the_home_and_the_network() {
    let folder = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(folder.path()).unwrap();
    let home = folder.join("home");
    fs::create_dir_all(home.join("tools")).unwrap();
    fs::write(home.join("secret"), "secret").unwrap();
    fs::write(home.join("tools/tool"), "tool").unwrap();
    let Some(environment) = sheltered(&home) else {
        return;
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let socket = folder.join("agent");
    let _agent = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    // Each line says whether something could be done.
    let script = r#"
        can() { if eval "$2" >/dev/null 2>&1; then echo "$1"; fi; }
        can "read the home" 'cat "$HOME/secret"'
        can "read a tool" 'cat "$HOME/tools/tool"'
        can "write a tool" 'echo > "$HOME/tools/tool"'
        can "read the tree" 'cat "$TREE/src/main.rs"'
        can "write the tree" 'echo > "$TREE/new"'
        can "write the scratch" 'echo > "$SCRATCH/new"'
        can "write the kept" 'echo > "$KEPT/new"'
        can "write the system" 'echo > /etc/new'
        can "see other copies" 'ls "$TREE/../../../1.lock" "$TREE/../../../0.lock"'
        can "see the runtime folder" 'ls /run/user'
        can "reach the network" "$CONNECT"
        can "see the outside" 'test "$(ls -d /proc/[0-9]* | wc -l)" -gt 20'
        can "signal the outside" "kill -0 $OUTSIDE"
        can "see a socket" 'test -e "$SOCKET"'
        can "see where sockets are" 'ls -d /run/dbus /run/systemd /nix/var /var/lib /tmp/.X11-unix'
        env
    "#;
    let output = Arc::new(Mutex::new(String::new()));
    let fake = Fake::default();
    let seen = Arc::clone(&output);
    let (bash, tools) = (found("bash"), home.join("tools"));
    let languages = Languages::with(
        folder.join("cache"),
        environment,
        None,
        Box::new(move |_, workshop| {
            let connect = format!("echo > /dev/tcp/127.0.0.1/{port}");
            let output = (workshop.run)(Tool {
                program: bash.clone(),
                arguments: vec!["-c".into(), script.into()],
                folder: workshop.scratch.to_owned(),
                environment: [
                    ("TREE", workshop.tree.as_os_str().to_owned()),
                    ("SCRATCH", workshop.scratch.as_os_str().to_owned()),
                    ("KEPT", workshop.kept.as_os_str().to_owned()),
                    ("CONNECT", connect.into()),
                    ("SOCKET", socket.clone().into()),
                    ("OUTSIDE", std::process::id().to_string().into()),
                ]
                .map(|(name, value)| (name.into(), value))
                .into(),
                readable: vec![tools.clone()],
                writable: Vec::new(),
            })
            .unwrap();
            *seen.lock().unwrap() = String::from_utf8(output.stdout).unwrap();
            Ok(fake.launch())
        }),
        quick(),
    );
    let mut ask = definition_in("a");
    ask.isolation = Isolation::Required;
    until_so("a tool that ran", || {
        languages.ask(&ask, |tree| {
            fs::create_dir(tree.join("src")).unwrap();
            fs::write(tree.join("src/main.rs"), MAIN).map_err(|error| error.to_string())
        });
        !output.lock().unwrap().is_empty()
    });
    let output = output.lock().unwrap().clone();
    let (could, environment): (Vec<_>, Vec<_>) =
        output.lines().partition(|line| !line.contains('='));
    assert_eq!(
        could,
        [
            "read a tool",
            "read the tree",
            "write the scratch",
            "write the kept"
        ]
    );
    for name in ["SECRET_TOKEN=", "SSH_AUTH_SOCK="] {
        assert!(!environment.iter().any(|line| line.starts_with(name)));
    }
    assert!(environment.iter().any(|line| line.starts_with("PATH=")));
}

#[cfg(target_os = "linux")]
#[test]
fn a_server_in_a_sandbox_answers_and_leaves_nothing_running() {
    let home = tempfile::tempdir().unwrap();
    let Some(environment) = sheltered(home.path()) else {
        return;
    };
    let mut bench = Bench::with(quick(), environment, knows_greet, |_| {});
    let mut ask = definition_in("a");
    ask.isolation = Isolation::Required;
    assert_eq!(bench.definitions(&ask).len(), 1);
    // Its processes have other numbers inside, so they are known by a folder
    // that they were started with.
    let mark = bench.fake.folder.to_str().unwrap().to_owned();
    let running = || {
        let processes = fs::read_dir("/proc").unwrap().flatten();
        processes
            .filter_map(|process| fs::read(process.path().join("cmdline")).ok())
            .filter(|line| String::from_utf8_lossy(line).contains(&mark))
            .count()
    };
    assert!(running() >= 2);
    drop(bench.languages.take());
    until_so("an end", || running() == 0);
    assert!(!bench.trees()[0].exists());
}
