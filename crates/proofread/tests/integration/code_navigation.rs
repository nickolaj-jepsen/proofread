//! Asking where a name is defined and used, of servers that are played here.
//! The repositories, the trees and the fetched commits are real.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Modifiers, Role, TestAppContext, VisualTestContext, Window,
    point, px, size,
};
use proofread::{ExtensionSources, StateStore};
use proofread_github_standin::{GitHub, PrFile, PullRequest};
use proofread_language::{
    Answer, Ask, Definition, Failure, Found, Isolation, Language, Languages, Progress, Question,
    Source, Stage,
};

use crate::support;
use crate::support::plugins::{bundled_plugins, open_pull_request, pull_request};

const CARD: &str = "proofread-code-card";
const HEADING: &str = "proofread-code-card-heading";
const NOTE: &str = "proofread-code-note";
const PAGE: &str = "proofread-source";
const LOOKUP: &str = "proofread-lookup";
const TO_DIFF: &str = "proofread-source-to-diff";
const PROBLEM: &str = "proofread-code-card-problem";

const MISSING: &str = "Names from installed packages are missing.";

const SUM: &str = "pub fn sum(a: u32, b: u32) -> u32 {\n    a + b\n}\n";
const TEST: &str = "#[test]\nfn adds() {\n    assert_eq!(sum(1, 1), 2);\n}\n";
const OUTSIDE: &str = "pub fn print(value: u32) {}\n";

/// Line 4 is the one the commit changes, and line 70 is far below it.
fn main_rs(line: &str) -> String {
    let mut text = format!("use crate::sum;\n\nfn main() {{\n{line}\n    print(4);\n}}\n");
    for number in 7..70 {
        text.push_str(&format!("// line {number}\n"));
    }
    text + "fn far() { sum(5, 6); }\n"
}

const OLD: &str = "    let old = sum(1, 2);";
const NEW: &str = "    let new = sum(3, 4);";

fn found(path: &str, line: usize, text: &str, name: &str) -> Found {
    let start = text.find(name).expect("the name is in the line");
    Found {
        source: Source::Tree(path.to_owned()),
        line,
        name: start..start + name.len(),
        text: text.to_owned(),
        is_test: path.starts_with("tests/"),
    }
}

fn defined(found: Found) -> Definition {
    Definition {
        first_line: found.line,
        excerpt: vec![found.text.clone()],
        found,
    }
}

fn sum_defined() -> Definition {
    let line = SUM.lines().next().expect("a line");
    Definition {
        excerpt: SUM.lines().map(str::to_owned).collect(),
        ..defined(found("src/sum.rs", 1, line, "sum"))
    }
}

/// The same answer, of which something may be missing.
fn with_note(progress: Progress) -> Progress {
    match progress {
        Progress::Done { answer, .. } => Progress::Done {
            answer,
            notes: vec![MISSING.to_owned()],
        },
        progress => progress,
    }
}

fn no_server() -> Progress {
    Progress::Failed(Failure::NoServer {
        language: Language::Rust,
        sought: "rust-analyzer".to_owned(),
    })
}

fn definitions(found: Vec<Definition>) -> Progress {
    Progress::Done {
        answer: Answer::Definitions(found),
        notes: Vec::new(),
    }
}

fn uses(uses: Vec<Found>, left_out: usize) -> Progress {
    Progress::Done {
        answer: Answer::Uses { uses, left_out },
        notes: Vec::new(),
    }
}

fn is_uses(ask: &Ask) -> bool {
    matches!(ask.question, Question::Uses(_))
}

/// Every use of `sum` in the new tree.
fn uses_of_sum() -> Vec<Found> {
    vec![
        found("src/main.rs", 1, "use crate::sum;", "sum"),
        found("src/main.rs", 4, NEW, "sum"),
        found("src/main.rs", 70, "fn far() { sum(5, 6); }", "sum"),
        found(
            "src/sum.rs",
            1,
            "pub fn sum(a: u32, b: u32) -> u32 {",
            "sum",
        ),
        found("tests/t.rs", 3, "    assert_eq!(sum(1, 1), 2);", "sum"),
    ]
}

fn about_sum(ask: &Ask) -> Progress {
    if is_uses(ask) {
        uses(uses_of_sum(), 0)
    } else {
        definitions(vec![sum_defined()])
    }
}

type Reply = Box<dyn Fn(&Ask) -> Progress + Send>;
type Fetched = Arc<Mutex<Vec<(PathBuf, String, Vec<String>)>>>;

/// The servers, as they are played.
#[derive(Clone)]
struct Servers {
    asks: Arc<Mutex<Vec<Ask>>>,
    reply: Arc<Mutex<Reply>>,
    fetched: Fetched,
    /// What a fetch fails with.
    refused: Arc<Mutex<Option<String>>>,
    languages: Arc<OnceLock<Languages>>,
}

impl Servers {
    fn new() -> Self {
        Self {
            asks: Arc::default(),
            reply: Arc::new(Mutex::new(Box::new(about_sum))),
            fetched: Arc::default(),
            refused: Arc::default(),
            languages: Arc::default(),
        }
    }

    fn reply(&self, reply: impl Fn(&Ask) -> Progress + Send + 'static) {
        *self.reply.lock().expect("the reply") = Box::new(reply);
    }

    fn asks(&self) -> Vec<Ask> {
        self.asks.lock().expect("the asks").clone()
    }

    fn asked_uses(&self) -> Ask {
        let mut asks = self.asks().into_iter();
        asks.rfind(is_uses).expect("uses were asked for")
    }

    fn last(&self) -> Ask {
        self.asks().last().cloned().expect("something was asked")
    }

    fn languages(&self) -> Languages {
        self.languages.get().cloned().expect("the servers")
    }

    /// `upstream` is the repository that an address leads to.
    fn install(&self, cache: &Path, upstream: Option<PathBuf>, cx: &mut TestAppContext) {
        let (asks, reply) = (self.asks.clone(), self.reply.clone());
        let languages = Languages::answered_by(
            move |ask| {
                asks.lock().expect("the asks").push(ask.clone());
                reply.lock().expect("the reply")(ask)
            },
            |source| match source {
                Source::Outside { .. } => Ok(OUTSIDE.to_owned()),
                Source::Tree(path) => Err(format!("{path} is in the tree.")),
            },
        );
        self.languages.set(languages.clone()).ok();
        let (fetched, refused) = (self.fetched.clone(), self.refused.clone());
        let fetch = move |store: &Path, address: &str, commits: &[&str], _: &_| {
            fetched.lock().expect("the fetches").push((
                store.to_owned(),
                address.to_owned(),
                commits.iter().map(|commit| (*commit).to_owned()).collect(),
            ));
            if let Some(problem) = refused.lock().expect("the refusal").clone() {
                return Err(problem);
            }
            let failed = |error: git2::Error| error.message().to_owned();
            let store = git2::Repository::init_bare(store).map_err(failed)?;
            let from = upstream.as_ref().ok_or("There is no such repository.")?;
            let from = from.to_str().ok_or("not text")?;
            store
                .remote_anonymous(from)
                .and_then(|mut remote| remote.fetch(commits, None, None))
                .map_err(failed)
        };
        cx.update(|cx| proofread::set_code_service(languages, cache.to_owned(), fetch, cx));
    }
}

struct Setup {
    root: tempfile::TempDir,
    repository: git2::Repository,
}

struct Reader {
    root: tempfile::TempDir,
    handle: AnyWindowHandle,
    servers: Servers,
}

impl Setup {
    fn empty() -> Self {
        let root = tempfile::tempdir().expect("a temporary directory");
        for directory in ["work/src", "work/tests", "empty"] {
            std::fs::create_dir_all(root.path().join(directory)).expect("a directory");
        }
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(root.path().join("work"), &options)
            .expect("a new repository");
        Self { root, repository }
    }

    /// `main` with the code, and `feature` with one commit that changes a line
    /// of it.
    fn new() -> Self {
        let setup = Self::empty();
        setup.write("src/main.rs", &main_rs(OLD));
        setup.write("src/sum.rs", SUM);
        setup.write("tests/t.rs", TEST);
        setup.write("notes.txt", "one\n");
        let base = setup.commit("Begin");
        let base = setup.repository.find_commit(base).expect("the commit");
        setup
            .repository
            .branch("feature", &base, false)
            .expect("a branch");
        setup
            .repository
            .set_head("refs/heads/feature")
            .expect("on the branch");
        setup.write("src/main.rs", &main_rs(NEW));
        setup.commit("Add other numbers");
        drop(base);
        setup
    }

    fn work(&self) -> PathBuf {
        let work = self.root.path().join("work");
        work.canonicalize().expect("the checkout")
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.work().join(path);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, text).expect("a file");
    }

    fn commit(&self, message: &str) -> git2::Oid {
        let mut index = self.repository.index().expect("an index");
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .expect("stage");
        index.write().expect("write the index");
        let tree = index.write_tree().expect("a tree");
        let tree = self.repository.find_tree(tree).expect("the tree");
        let author =
            git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1_700_000_000, 0))
                .expect("a signature");
        let parent = self.repository.head().ok();
        let parent = parent.map(|head| head.peel_to_commit().expect("a commit"));
        self.repository
            .commit(
                Some("HEAD"),
                &author,
                &author,
                message,
                &tree,
                &parent.iter().collect::<Vec<_>>(),
            )
            .expect("commit")
    }

    fn tree_of(&self, branch: &str) -> String {
        let commit = self.repository.revparse_single(branch).expect("a commit");
        commit.peel_to_tree().expect("its tree").id().to_string()
    }

    fn open(self, cx: &mut TestAppContext) -> Reader {
        let sources = ExtensionSources::at(
            self.root.path().join("plugins"),
            self.root.path().join("data"),
        )
        .with_bundled_dir(self.root.path().join("empty"));
        self.open_with(sources, None, cx)
    }

    fn open_with(
        self,
        sources: ExtensionSources,
        upstream: Option<PathBuf>,
        cx: &mut TestAppContext,
    ) -> Reader {
        cx.executor().allow_parking();
        cx.update(proofread::init);
        let servers = Servers::new();
        servers.install(&self.root.path().join("cache"), upstream, cx);
        let store = StateStore::at(self.root.path().join("state/workspace.json"));
        let entry = support::Entry::Repository(sources, Some(store), self.work());
        let (handle, _) = support::open_app(cx, entry);
        let reader = Reader {
            root: self.root,
            handle,
            servers,
        };
        reader.until(cx, "the newest commit", |window| {
            window.try_find("proofread-file-indicator").is_some()
        });
        reader
    }
}

fn label(window: &Window, id: &str) -> Option<String> {
    let found = window.try_find(id.to_owned())?;
    found.label().map(str::to_owned)
}

/// The rows of the overlay's list, from the top, by what they are called.
fn rows(window: &Window) -> Vec<String> {
    let mut rows: Vec<_> = window
        .elements()
        .into_iter()
        .filter(|element| {
            let id = element.path().last().map(ToString::to_string);
            id.is_some_and(|id| {
                [
                    "proofread-lookup-group/",
                    "proofread-lookup-file/",
                    "proofread-lookup-line/",
                ]
                .iter()
                .any(|start| id.starts_with(start))
            })
        })
        .filter_map(|row| Some((row.bounds().top(), row.label()?.to_owned())))
        .collect();
    rows.sort_by(|(a, _), (b, _)| a.partial_cmp(b).expect("a place"));
    rows.into_iter().map(|(_, words)| words).collect()
}

fn chosen_row(window: &Window) -> Option<String> {
    window
        .find_all_by_role(Role::TreeItem)
        .into_iter()
        .find(|row| {
            let id = row.path().last().map(ToString::to_string);
            id.is_some_and(|id| id.starts_with("proofread-lookup-")) && row.selected() == Some(true)
        })
        .and_then(|row| row.label().map(str::to_owned))
}

impl Reader {
    fn until(&self, cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&Window) -> bool) {
        for _ in 0..200 {
            // Between two looks at an answer the clock has to go on.
            cx.executor().advance_clock(Duration::from_millis(200));
            if support::settle_within(cx, self.handle, Duration::from_millis(20), &mut done) {
                return;
            }
        }
        let seen = self.frame(cx, |window| {
            let elements = window.elements().into_iter();
            elements
                .filter(|element| element.visible())
                .filter_map(|element| support::name(&element).map(str::to_owned))
                .collect::<Vec<_>>()
        });
        panic!("{what} did not come; the window shows {seen:#?}");
    }

    fn until_label(&self, cx: &mut TestAppContext, id: &str, words: &str) {
        self.until(cx, &format!("{words:?} in {id}"), |window| {
            label(window, id).is_some_and(|label| label.contains(words))
        });
    }

    fn frame<T>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Window) -> T) -> T {
        cx.run_until_parked();
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            read(window)
        })
        .expect("render")
    }

    fn has(&self, cx: &mut TestAppContext, id: &str) -> bool {
        self.frame(cx, |window| window.try_find(id.to_owned()).is_some())
    }

    fn label(&self, cx: &mut TestAppContext, id: &str) -> Option<String> {
        self.frame(cx, |window| label(window, id))
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.handle, |_, window, cx| window.press(key, cx))
            .expect("press");
        self.frame(cx, |_| ());
    }

    fn click(&self, cx: &mut TestAppContext, id: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id.to_owned(), cx);
        })
        .expect("click");
        self.frame(cx, |_| ());
    }

    fn run(&self, cx: &mut TestAppContext, command: &str) {
        support::run_command_via(cx, self.handle, command);
        self.frame(cx, |_| ());
    }

    /// In the settings, which stay open, and typing goes on in them. Then they
    /// are closed.
    fn choose_program(&self, cx: &mut TestAppContext, name: &str) {
        let has_program = |ask: &Ask| {
            let program = ask.programs.get(&Language::Rust);
            program.is_some_and(|program| program.ends_with(name))
        };
        let field = self.type_program(cx, name);
        for _ in 0..200 {
            if has_program(&self.servers.last()) {
                break;
            }
            cx.executor().advance_clock(Duration::from_millis(200));
            self.frame(cx, |_| ());
        }
        assert!(has_program(&self.servers.last()));
        let focused = self.frame(cx, |window| {
            let mut elements = window.elements().into_iter();
            let focused = elements.rfind(|element| element.focused() == Some(true));
            focused.map(|element| format!("{:?}", element.path()))
        });
        assert!(focused.is_some_and(|path| path.contains(field)));
        self.close_settings(cx);
    }

    fn type_program(&self, cx: &mut TestAppContext, name: &str) -> &'static str {
        let field = "proofread-setting/language-server-rust";
        self.click(cx, field);
        self.press(cx, "secondary-a");
        let path = self.root.path().join(name);
        cx.update_window(self.handle, |_, window, cx| {
            window.input(path.to_str().expect("a path in words"), cx);
        })
        .expect("type");
        self.press(cx, "enter");
        field
    }

    fn close_settings(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            support::close_settings(window, cx);
        })
        .expect("close the settings");
    }

    fn resize(&self, cx: &mut TestAppContext, width: f32) {
        let window = VisualTestContext::from_window(self.handle, cx);
        window.simulate_resize(size(px(width), px(760.)));
        self.frame(cx, |_| ());
    }

    /// With a key alone: the first name of the changed line is `new`.
    fn choose_sum(&self, cx: &mut TestAppContext, key: &str) {
        self.press(cx, key);
        // The name that was last asked about is asked about again.
        self.until(cx, "the names of the line", |window| {
            let shown = ["proofread-chosen-name", CARD];
            shown.iter().any(|id| window.try_find(*id).is_some())
        });
        if self.has(cx, CARD) {
            return;
        }
        for _ in 0..5 {
            let chosen = self.label(cx, "proofread-chosen-name");
            if chosen.is_some_and(|name| name.contains("sum")) {
                return self.press(cx, "enter");
            }
            self.press(cx, "right");
        }
        panic!("sum was not chosen");
    }

    fn allow(&self, cx: &mut TestAppContext) {
        self.until(cx, "the question", |window| {
            window.try_find("proofread-code-card-allow").is_some()
        });
        self.click(cx, "proofread-code-card-allow");
    }

    /// The repository is allowed from here on, and its card is on screen.
    fn define_sum(&self, cx: &mut TestAppContext) {
        self.choose_sum(cx, "f12");
        self.allow(cx);
        self.until(cx, "the definition", |window| {
            window.try_find("proofread-code-card-go").is_some()
        });
    }

    fn list_uses(&self, cx: &mut TestAppContext) {
        self.define_sum(cx);
        self.press(cx, "shift-f12");
        self.until(cx, "the uses", |window| !rows(window).is_empty());
    }

    fn path(&self, cx: &mut TestAppContext) -> Option<String> {
        self.label(cx, "proofread-source-path")
    }

    fn until_path(&self, cx: &mut TestAppContext, path: &str) {
        self.until_label(cx, "proofread-source-path", path);
    }

    /// The texts of the diff or the page that are on screen.
    fn shows_line(&self, cx: &mut TestAppContext, text: &str) -> bool {
        self.frame(cx, |window| {
            let height = window.viewport_size().height;
            window.elements().into_iter().any(|row| {
                row.value() == Some(text)
                    && row.bounds().top() >= px(0.)
                    && row.bounds().bottom() <= height
            })
        })
    }

    fn until_line(&self, cx: &mut TestAppContext, text: &str) {
        self.until(cx, &format!("the line {text:?}"), |window| {
            { window.elements().into_iter() }.any(|row| row.value() == Some(text) && row.visible())
        });
    }
}

#[gpui_kit::test]
fn a_name_is_looked_up_once_its_repository_is_allowed(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let tree = setup.tree_of("feature");
    let reader = setup.open(cx);
    reader.choose_sum(cx, "f12");
    reader.until_label(cx, HEADING, "Let rust-analyzer read this code?");
    assert!(reader.servers.asks().is_empty(), "nothing is asked before");

    reader.click(cx, "proofread-code-card-allow");
    reader.until_label(cx, "proofread-code-card-path", "src/sum.rs");
    let ask = reader.servers.last();
    assert_eq!(ask.tree.id, tree);
    assert_eq!(ask.isolation, Isolation::Preferred);
    let checkout = ask.checkout.expect("the checkout");
    assert_eq!(
        checkout.canonicalize().unwrap(),
        reader.root.path().join("work").canonicalize().unwrap()
    );
    let Question::Definition(place) = ask.question else {
        panic!("{:?}", ask.question);
    };
    assert_eq!(place.path, "src/main.rs");
    assert_eq!((place.line, place.column), (4, NEW.find("sum").unwrap()));

    // It is allowed now, so the next one is looked up at once.
    reader.press(cx, "escape");
    assert!(!reader.has(cx, CARD));
    let before = reader.servers.asks().len();
    reader.choose_sum(cx, "d");
    reader.until(cx, "the definition", |window| {
        window.try_find("proofread-code-card-go").is_some()
    });
    assert!(reader.servers.asks().len() > before);
    let kept = std::fs::read_to_string(reader.root.path().join("data/code-approvals.json"));
    assert!(kept.expect("it is saved").contains("work"));
}

#[gpui_kit::test]
fn a_name_is_clicked_with_the_secondary_key(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let state = setup.root.path().join("state/workspace.json");
    // A line is then as wide as its words.
    support::write_preferences(&state, r#""wrap_lines": false"#);
    let reader = setup.open(cx);
    let at = reader.frame(cx, |window| {
        let row = window
            .elements()
            .into_iter()
            .find(|row| row.value() == Some(NEW))
            .expect("the changed line");
        // A line of nothing but single columns.
        let wide = window
            .elements()
            .into_iter()
            .find(|row| row.value() == Some("use crate::sum;"))
            .expect("a plain line")
            .bounds();
        let column = wide.size.width / "use crate::sum;".len() as f32;
        let start = NEW.find("sum").unwrap() as f32 + 1.5;
        point(
            row.bounds().left() + column * start,
            row.bounds().center().y,
        )
    });
    let held = cx.update(|cx| Modifiers::secondary_key(cx));
    let mut window = VisualTestContext::from_window(reader.handle, cx);
    window.simulate_modifiers_change(held);
    window.simulate_mouse_move(at, None, held);
    window.simulate_click(at, held);
    window.simulate_modifiers_change(Modifiers::default());
    reader.allow(cx);
    reader.until_label(cx, "proofread-code-card-path", "src/sum.rs");
}

#[gpui_kit::test]
fn the_card_says_how_far_the_servers_are(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    let commit = reader.frame(cx, |window| {
        label(window, "proofread-commit-id").expect("the commit")
    });
    let working = |stage: Stage| move |_: &Ask| Progress::Working(stage.clone());
    reader.servers.reply(working(Stage::WritingFiles));
    reader.choose_sum(cx, "f12");
    reader.allow(cx);
    let status = "proofread-code-card-status";
    reader.until_label(cx, status, &format!("Writing the files of {commit}"));
    for (stage, words) in [
        (Stage::Starting, "Starting rust-analyzer"),
        (Stage::Indexing(None), "Indexing Rust\u{2026}"),
        (Stage::Indexing(Some(40)), "Indexing Rust\u{2026} 40%"),
        (Stage::Asking, "Looking up sum"),
    ] {
        reader.servers.reply(working(stage));
        reader.until_label(cx, status, words);
    }
    reader.servers.reply(about_sum);
    reader.until_label(cx, "proofread-code-card-path", "src/sum.rs");
    let asked = reader.servers.asks().len();
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert_eq!(reader.servers.asks().len(), asked, "it is answered");
}

#[gpui_kit::test]
fn definitions_and_what_is_asked_in_their_files_have_a_way_back(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.define_sum(cx);
    let asked = reader.servers.asks();
    reader.press(cx, "d");
    reader.until_line(cx, "pub fn sum(a: u32, b: u32) -> u32 {");
    assert!(!reader.has(cx, CARD), "the overlay takes the card's place");
    assert_eq!(reader.servers.asks().len(), asked.len(), "it is known");
    assert_eq!(reader.path(cx).as_deref(), Some("src/sum.rs"));
    assert_eq!(
        reader.frame(cx, rows),
        [
            "src/sum.rs",
            "src/sum.rs:1 pub fn sum(a: u32, b: u32) -> u32 {"
        ]
    );
    assert_eq!(
        reader.label(cx, "proofread-source-standing").as_deref(),
        Some("Not changed in this review")
    );
    assert!(!reader.has(cx, TO_DIFF));

    // Enter goes on to the file, whose names can be asked about in the same tree.
    reader.press(cx, "enter");
    reader.press(cx, "d");
    reader.press(cx, "enter");
    reader.until(cx, "the file's card", |window| {
        window.try_find("proofread-code-card-go").is_some()
    });
    let ask = reader.servers.last();
    assert_eq!(ask.tree, asked[0].tree);
    let Question::Definition(place) = ask.question else {
        panic!("{:?}", ask.question);
    };
    assert_eq!((place.path.as_str(), place.line), ("src/sum.rs", 1));
    let back = "proofread-lookup-back";
    assert!(!reader.has(cx, back));
    reader.press(cx, "enter");
    assert!(reader.has(cx, back));
    // The settings take its place for a while.
    reader.press(cx, "secondary-,");
    assert!(!reader.has(cx, LOOKUP));
    reader.close_settings(cx);
    reader.until(cx, "the way back", |window| window.try_find(back).is_some());

    reader.press(cx, "alt-left");
    assert!(!reader.has(cx, back));
    assert!(reader.has(cx, LOOKUP));
    reader.press(cx, "alt-left");
    assert!(!reader.has(cx, LOOKUP));
    assert!(reader.shows_line(cx, NEW));
    reader.press(cx, "alt-right");
    reader.until_line(cx, "pub fn sum(a: u32, b: u32) -> u32 {");
    reader.press(cx, "escape");
    assert!(!reader.has(cx, LOOKUP));
    reader.press(cx, "alt-left");
    assert_eq!(
        reader.label(cx, NOTE).as_deref(),
        Some("There is no earlier place to go back to."),
        "what was closed is not gone back to"
    );
}

#[gpui_kit::test]
fn closing_the_overlay_forgets_what_was_looked_up_in_it(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    let back = "proofread-lookup-back";
    let nest = |cx: &mut TestAppContext| {
        reader.press(cx, "d");
        reader.until_path(cx, "src/sum.rs");
        reader.press(cx, "enter");
        reader.press(cx, "d");
        reader.press(cx, "enter");
        reader.until(cx, "the file's card", |window| {
            window.try_find("proofread-code-card-go").is_some()
        });
        reader.press(cx, "enter");
        assert!(reader.has(cx, back));
    };
    let has_no_places = |cx: &mut TestAppContext| {
        assert!(!reader.has(cx, LOOKUP));
        for (key, words) in [("alt-left", "no earlier"), ("alt-right", "no later")] {
            reader.press(cx, key);
            assert!(!reader.has(cx, LOOKUP), "{key}");
            reader.until_label(cx, NOTE, words);
        }
    };
    reader.define_sum(cx);
    nest(cx);
    reader.press(cx, "alt-left");
    reader.press(cx, "escape");
    has_no_places(cx);

    // After the settings, too.
    reader.choose_sum(cx, "f12");
    reader.until(cx, "the card", |window| {
        window.try_find("proofread-code-card-go").is_some()
    });
    nest(cx);
    reader.press(cx, "secondary-,");
    reader.close_settings(cx);
    reader.until(cx, "the way back", |window| window.try_find(back).is_some());
    reader.press(cx, "escape");
    has_no_places(cx);
}

#[gpui_kit::test]
fn an_enter_that_nothing_takes_leaves_the_overlay_open(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.define_sum(cx);
    reader.press(cx, "d");
    reader.until_path(cx, "src/sum.rs");
    for _ in 0..3 {
        reader.press(cx, "enter");
        assert!(reader.has(cx, LOOKUP));
    }
    reader.servers.reply(|ask| match is_uses(ask) {
        true => Progress::Working(Stage::Indexing(None)),
        false => about_sum(ask),
    });
    reader.press(cx, "escape");
    reader.press(cx, "shift-f12");
    reader.until_label(cx, "proofread-lookup-working", "Indexing Rust");
    reader.press(cx, "enter");
    assert!(reader.has(cx, LOOKUP));
}

#[gpui_kit::test]
fn the_file_stays_with_its_list_while_a_group_is_chosen(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.list_uses(cx);
    reader.press(cx, "end");
    reader.until_path(cx, "tests/t.rs");
    reader.press(cx, "left");
    let group = reader.frame(cx, chosen_row);
    assert_eq!(group.as_deref(), Some("Tests, 1"));
    reader.press(cx, "d");
    reader.until_path(cx, "src/sum.rs");
    reader.press(cx, "shift-d");
    assert_eq!(reader.frame(cx, chosen_row), group);
    reader.until_path(cx, "tests/t.rs");
    reader.press(cx, "secondary-,");
    reader.close_settings(cx);
    reader.until_path(cx, "tests/t.rs");
    assert_eq!(reader.frame(cx, chosen_row), group);
}

#[gpui_kit::test]
fn a_dependency_is_read_but_not_asked_about(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.servers.reply(|_| {
        definitions(vec![defined(Found {
            source: Source::Outside {
                label: "printer 1.0.0/src/lib.rs".to_owned(),
                path: "/registry/printer-1.0.0/src/lib.rs".into(),
            },
            ..found("", 1, OUTSIDE.trim_end(), "print")
        })])
    });
    reader.define_sum(cx);
    reader.click(cx, "proofread-code-card-go");
    reader.until_line(cx, OUTSIDE.trim_end());
    reader.press(cx, "enter");
    assert_eq!(
        reader.label(cx, "proofread-source-standing").as_deref(),
        Some("Outside this repository")
    );
    let asked = reader.servers.asks().len();
    reader.press(cx, "d");
    let note = reader.label(cx, NOTE).expect("the reason");
    assert!(note.contains("outside the repository"), "{note}");
    assert_eq!(reader.servers.asks().len(), asked);
}

#[gpui_kit::test]
fn a_line_that_is_in_the_diff_is_shown_there_and_the_list_come_back_to(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.servers.reply(|ask| match is_uses(ask) {
        true => uses(uses_of_sum(), 0),
        false => about_sum(ask),
    });
    reader.list_uses(cx);
    let far = "src/main.rs:70 fn far() { sum(5, 6); }";
    reader.press(cx, "down");
    reader.press(cx, "down");
    assert_eq!(reader.frame(cx, chosen_row).as_deref(), Some(far));
    reader.until_path(cx, "src/main.rs");
    assert!(reader.has(cx, TO_DIFF));
    reader.press(cx, "enter");
    assert!(!reader.has(cx, LOOKUP));
    reader.until_line(cx, "fn far() { sum(5, 6); }");

    reader.press(cx, "alt-left");
    assert_eq!(reader.frame(cx, chosen_row).as_deref(), Some(far));
    // The one before it, with the button.
    reader.press(cx, "up");
    reader.click(cx, TO_DIFF);
    assert!(!reader.has(cx, LOOKUP));
    assert!(reader.shows_line(cx, NEW));
}

#[gpui_kit::test]
fn one_of_several_definitions_is_chosen(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.servers.reply(|_| {
        definitions(vec![
            sum_defined(),
            defined(found("tests/t.rs", 2, "fn adds() {", "adds")),
        ])
    });
    reader.choose_sum(cx, "f12");
    reader.allow(cx);
    reader.until(cx, "the definitions", |window| {
        window.try_find("proofread-code-card-list").is_some()
    });
    reader.press(cx, "down");
    reader.press(cx, "enter");
    reader.press(cx, "enter");
    reader.until_line(cx, "fn adds() {");
    assert_eq!(reader.path(cx).as_deref(), Some("tests/t.rs"));
    let chosen = "tests/t.rs:2 fn adds() {";
    assert_eq!(reader.frame(cx, chosen_row).as_deref(), Some(chosen));
    assert_eq!(reader.frame(cx, rows).len(), 4);
    reader.press(cx, "up");
    reader.until_path(cx, "src/sum.rs");
}

#[gpui_kit::test]
fn a_removed_line_is_looked_up_in_the_code_before(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let base = setup.tree_of("main");
    let commit = setup.repository.revparse_single("main").unwrap().id();
    let base_commit = commit.to_string()[..7].to_owned();
    let reader = setup.open(cx);
    reader.run(cx, "Select the next line");
    // The removed line 4 is drawn above the new one.
    for _ in 0..4 {
        reader.press(cx, "up");
        reader.press(cx, "d");
        let has_old = reader
            .label(cx, "proofread-chosen-name")
            .is_some_and(|name| name.contains("old"));
        if has_old {
            break;
        }
        reader.press(cx, "escape");
    }
    reader.press(cx, "right");
    reader.press(cx, "enter");
    reader.allow(cx);
    reader.until_label(cx, "proofread-code-card-path", "src/sum.rs");
    let ask = reader.servers.last();
    assert_eq!(ask.tree.id, base);
    let Question::Definition(place) = ask.question else {
        panic!("{:?}", ask.question);
    };
    assert_eq!((place.line, place.column), (4, OLD.find("sum").unwrap()));

    // What it leads to is of the code before, too.
    reader.press(cx, "shift-f12");
    reader.until(cx, "the uses", |window| !rows(window).is_empty());
    assert_eq!(reader.servers.asked_uses().tree.id, base);
    assert_eq!(
        reader.label(cx, "proofread-lookup-name"),
        Some(format!("Uses of sum at {base_commit}, before the change"))
    );
    reader.press(cx, "end");
    reader.until_line(cx, "    assert_eq!(sum(1, 1), 2);");
}

#[gpui_kit::test]
fn the_uses_are_listed_with_those_of_the_review_first_and_read_beside_it(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.servers.reply(|ask| {
        if is_uses(ask) {
            uses(uses_of_sum(), 120)
        } else {
            about_sum(ask)
        }
    });
    reader.list_uses(cx);
    assert!(!reader.has(cx, CARD), "the overlay takes the card's place");
    assert_eq!(reader.servers.asked_uses().first, ["src/main.rs"]);
    assert_eq!(
        reader.frame(cx, rows),
        [
            "In this review, 3",
            "src/main.rs",
            "src/main.rs:1 use crate::sum;",
            "src/main.rs:4 let new = sum(3, 4);, changed",
            "src/main.rs:70 fn far() { sum(5, 6); }",
            "Elsewhere, 1",
            "src/sum.rs",
            "src/sum.rs:1 pub fn sum(a: u32, b: u32) -> u32 {",
            "Tests, 1",
            "tests/t.rs",
            "tests/t.rs:3 assert_eq!(sum(1, 1), 2);",
        ]
    );
    let notes = reader.label(cx, "proofread-lookup-notes");
    assert_eq!(notes.as_deref(), Some("and 120 more are not listed"));

    // The keyboard is in the list, on the first use, and its file is on show.
    let first = "src/main.rs:1 use crate::sum;";
    assert_eq!(reader.frame(cx, chosen_row).as_deref(), Some(first));
    reader.until_path(cx, "src/main.rs");
    reader.press(cx, "end");
    let last = "tests/t.rs:3 assert_eq!(sum(1, 1), 2);";
    assert_eq!(reader.frame(cx, chosen_row).as_deref(), Some(last));
    reader.until_line(cx, "    assert_eq!(sum(1, 1), 2);");
    assert_eq!(reader.path(cx).as_deref(), Some("tests/t.rs"));
    assert!(reader.has(cx, LOOKUP));

    // A group is folded from the keyboard, and with a click opened again.
    reader.press(cx, "left");
    assert_eq!(reader.frame(cx, rows).len(), 9);
    assert_eq!(reader.path(cx).as_deref(), Some("tests/t.rs"));
    reader.click(cx, "proofread-lookup-group/tests");
    assert_eq!(reader.frame(cx, rows).len(), 11);
    reader.click(cx, "proofread-lookup-line/3");
    reader.until_path(cx, "src/sum.rs");
    reader.press(cx, "escape");
    assert!(!reader.has(cx, LOOKUP));
    reader.press(cx, "down");
    assert!(reader.shows_line(cx, NEW), "the keys are the diff's again");
}

#[gpui_kit::test]
fn the_overlay_goes_from_one_list_to_the_other(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.list_uses(cx);
    let asked = reader.servers.asks().len();
    // The card had the definition.
    reader.press(cx, "d");
    assert_eq!(reader.frame(cx, rows).len(), 2);
    let name = "proofread-lookup-name";
    assert!(
        reader
            .label(cx, name)
            .unwrap()
            .starts_with("Definitions of sum")
    );
    reader.until_path(cx, "src/sum.rs");
    reader.press(cx, "shift-d");
    assert!(reader.label(cx, name).unwrap().starts_with("Uses of sum"));
    assert!(reader.frame(cx, rows).len() > 2);
    assert_eq!(reader.servers.asks().len(), asked, "both are known");

    // Asked for straight from the diff, the other is not known yet.
    reader.press(cx, "escape");
    reader.press(cx, "shift-d");
    reader.until(cx, "the uses", |window| !rows(window).is_empty());
    let before = reader.servers.asks().len();
    cx.update_window(reader.handle, |_, window, cx| {
        window.render_frame(cx);
        window.within("proofread-lookup-tabs").click(0_usize, cx);
    })
    .expect("choose the tab");
    reader.until(cx, "the definition", |window| rows(window).len() == 2);
    assert!(reader.servers.asks().len() > before);
}

#[gpui_kit::test]
fn a_late_answer_is_not_shown_in_another_commit(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let first = setup.repository.revparse_single("main").unwrap().id();
    let reader = setup.open(cx);
    reader
        .servers
        .reply(|_| Progress::Working(Stage::Indexing(None)));
    reader.choose_sum(cx, "f12");
    reader.allow(cx);
    reader.until_label(cx, "proofread-code-card-status", "Indexing Rust");
    reader.click(cx, &support::commit_row_id(&first.to_string()));
    reader.until(cx, "the first commit", |window| {
        label(window, "proofread-commit-subject").as_deref() == Some("Begin")
            && window.try_find("proofread-file-indicator").is_some()
    });
    reader.servers.reply(about_sum);
    let asked = reader.servers.asks().len();
    cx.executor().advance_clock(Duration::from_secs(5));
    assert!(!reader.has(cx, CARD));
    assert_eq!(reader.servers.asks().len(), asked);
}

#[gpui_kit::test]
fn a_failure_says_why_and_what_to_do(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    let settings = "proofread-code-card-settings";
    let fails = |why: &'static str| move |_: &Ask| Progress::Failed(Failure::Other(why.to_owned()));
    reader.servers.reply(|_| no_server());
    reader.choose_sum(cx, "f12");
    reader.allow(cx);
    reader.until_label(cx, PROBLEM, "rust-analyzer was not found");
    assert!(reader.has(cx, settings));

    let why = "This revision has no Cargo.toml.";
    reader.servers.reply(fails(why));
    reader.click(cx, "proofread-code-card-retry");
    reader.until_label(cx, PROBLEM, why);
    assert!(!reader.has(cx, settings), "no program helps with that");

    let why = "rust-analyzer was not found. Direnv has not been allowed.";
    reader.servers.reply(fails(why));
    reader.click(cx, "proofread-code-card-retry");
    reader.until_label(cx, PROBLEM, why);
    assert!(reader.has(cx, settings));
}

#[gpui_kit::test]
fn a_program_that_is_chosen_is_asked_at_once(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.servers.reply(|_| no_server());
    reader.choose_sum(cx, "f12");
    reader.allow(cx);
    reader.until_label(cx, PROBLEM, "rust-analyzer was not found");
    reader.click(cx, "proofread-code-card-settings");
    reader.servers.reply(about_sum);
    reader.choose_program(cx, "one");
    reader.until_label(cx, "proofread-code-card-path", "src/sum.rs");

    // Asked for straight from the diff, neither list is known.
    reader.servers.reply(|_| no_server());
    let problem = "proofread-lookup-problem";
    reader.press(cx, "escape");
    reader.press(cx, "shift-f12");
    reader.until_label(cx, problem, "rust-analyzer was not found");
    reader.press(cx, "d");
    reader.until_label(cx, problem, "rust-analyzer was not found");
    reader.click(cx, "proofread-lookup-settings");
    assert!(!reader.has(cx, LOOKUP), "the settings take its place");
    reader.servers.reply(about_sum);
    reader.type_program(cx, "two");
    reader.close_settings(cx);
    reader.until(cx, "the definition", |window| rows(window).len() == 2);
    reader.press(cx, "shift-d");
    reader.until(cx, "the uses", |window| rows(window).len() > 2);
    let program = &reader.servers.last().programs[&Language::Rust];
    assert!(program.ends_with("two"));
}

#[gpui_kit::test]
fn what_an_answer_may_miss_is_said_beside_it(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.servers.reply(|ask| with_note(about_sum(ask)));
    reader.define_sum(cx);
    let note = reader.frame(cx, |window| {
        let note = window.try_find(("proofread-code-card-note", 0_usize))?;
        note.label().map(str::to_owned)
    });
    assert_eq!(note.as_deref(), Some(MISSING));

    let notes = "proofread-lookup-notes";
    reader.press(cx, "shift-f12");
    reader.until(cx, "the uses", |window| !rows(window).is_empty());
    assert_eq!(reader.label(cx, notes).as_deref(), Some(MISSING));
    reader.press(cx, "f12");
    assert_eq!(reader.label(cx, notes).as_deref(), Some(MISSING));
    reader.press(cx, "escape");

    reader.servers.reply(|ask| match is_uses(ask) {
        true => with_note(uses(Vec::new(), 0)),
        false => about_sum(ask),
    });
    reader.press(cx, "shift-f12");
    reader.until_label(cx, "proofread-lookup-none", "No uses of sum found.");
    assert_eq!(reader.label(cx, notes).as_deref(), Some(MISSING));
}

#[gpui_kit::test]
fn uses_that_fail_or_are_none_are_said_in_the_list(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.define_sum(cx);
    reader
        .servers
        .reply(|_| Progress::Failed(Failure::Other("It stopped.".to_owned())));
    reader.press(cx, "shift-f12");
    reader.until_label(cx, "proofread-lookup-problem", "It stopped.");
    reader.servers.reply(|ask| {
        if is_uses(ask) {
            uses(Vec::new(), 0)
        } else {
            about_sum(ask)
        }
    });
    reader.click(cx, "proofread-lookup-retry");
    reader.until_label(cx, "proofread-lookup-none", "No uses of sum found.");
}

#[gpui_kit::test]
fn a_key_that_can_do_nothing_says_why(cx: &mut TestAppContext) {
    let setup = Setup::new();
    setup.write("notes.txt", "one\ntwo\n");
    setup.commit("Only words");
    let reader = setup.open(cx);
    reader.press(cx, "f12");
    let note = reader.label(cx, NOTE).expect("the reason");
    assert!(note.contains("Rust, TypeScript"), "{note}");
    let palette = cx
        .update_window(reader.handle, |_, window, cx| {
            window.render_frame(cx);
            support::command_label(window, cx, "Go to definition", "go-to-definition")
        })
        .expect("the palette")
        .expect("the command");
    assert!(palette.contains("Rust, TypeScript"), "{palette}");
    assert!(reader.servers.asks().is_empty());
}

/// Chooses the uncommitted changes in the history.
fn show_changes(reader: &Reader, cx: &mut TestAppContext) {
    let changes = |window: &Window| {
        let rows = window.find_all_by_role(Role::ListItem).into_iter();
        rows.filter(|row| {
            row.label()
                .is_some_and(|label| label.contains("Uncommitted"))
        })
        .map(|row| row.bounds().center())
        .next()
    };
    reader.until(cx, "the row of changes", |window| changes(window).is_some());
    cx.update_window(reader.handle, |_, window, cx| {
        let row = changes(window).expect("the row");
        window.pointer_down(row, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(row, gpui_kit::MouseButton::Left, cx);
    })
    .expect("choose the changes");
    reader.until(cx, "the changes", |window| {
        window.try_find("proofread-commit-subject").is_none()
            && window.try_find("proofread-file-indicator").is_some()
    });
}

#[gpui_kit::test]
fn uncommitted_changes_are_looked_up_once_they_are_a_review(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let changed = NEW.replace("sum(", "sum(1 + ");
    setup.write("src/main.rs", &main_rs(&changed));
    let reader = setup.open(cx);
    show_changes(&reader, cx);
    reader.press(cx, "f12");
    reader.until_label(cx, NOTE, "Start a review of these changes");

    reader.run(cx, "review uncommitted changes");
    reader.until(cx, "the review", |window| {
        window.try_find("proofread-finish-review").is_some()
    });
    reader.define_sum(cx);
    assert_eq!(reader.servers.last().isolation, Isolation::Preferred);
}

#[gpui_kit::test]
fn staged_changes_say_at_once_that_they_need_a_review(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let changed = NEW.replace("sum(", "sum(1 + ");
    setup.write("src/main.rs", &main_rs(&changed));
    let mut index = setup.repository.index().expect("an index");
    index.add_path(Path::new("src/main.rs")).expect("stage");
    index.write().expect("write the index");
    let reader = setup.open(cx);
    show_changes(&reader, cx);
    reader.until_line(cx, &changed);
    reader.press(cx, "f12");
    reader.until_label(cx, NOTE, "Start a review of these changes");
    assert!(!reader.has(cx, "proofread-chosen-name"));
}

fn compare(reader: &Reader, cx: &mut TestAppContext) {
    cx.update_window(reader.handle, |_, window, cx| {
        window.render_frame(cx);
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("compare");
    for branch in [
        "proofread-branch-target/refs/heads/main",
        "proofread-branch-feature/refs/heads/feature",
    ] {
        reader.until(cx, "the branch", |window| window.try_find(branch).is_some());
        reader.click(cx, branch);
    }
    reader.until(cx, "the branch review", |window| {
        window.try_find("proofread-write-finding").is_some()
            && window.try_find("proofread-file-indicator").is_some()
    });
}

#[gpui_kit::test]
fn in_the_smallest_window_the_list_and_the_file_both_have_room(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    compare(&reader, cx);
    reader.resize(cx, 728.);
    reader.define_sum(cx);
    reader.press(cx, "shift-d");
    reader.until(cx, "the uses", |window| !rows(window).is_empty());
    reader.until_path(cx, "src/main.rs");
    let (list, page, window) = reader.frame(cx, |window| {
        let bounds = |id: &'static str| window.find(id).bounds();
        let width = window.viewport_size().width;
        (bounds("proofread-lookup-list"), bounds(PAGE), width)
    });
    assert!(list.size.width > px(200.), "{list:?}");
    assert!(page.size.width > px(400.), "{page:?}");
    assert!(list.right() <= page.left() && page.right() <= window);
    reader.press(cx, "down");
    reader.press(cx, "enter");
    assert!(!reader.has(cx, LOOKUP));
    assert!(reader.shows_line(cx, NEW));
}

#[gpui_kit::test]
fn the_keys_of_the_review_do_nothing_under_the_overlay(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    compare(&reader, cx);
    reader.define_sum(cx);
    reader.press(cx, "d");
    reader.until(cx, "the overlay", |window| {
        window.try_find(LOOKUP).is_some()
    });
    for key in ["c", "s", "r"] {
        reader.press(cx, key);
    }
    assert!(!reader.has(cx, "proofread-composer"));
    assert!(!reader.has(cx, "proofread-finish-heading"));
    // The palette takes its place, and is not over it.
    reader.press(cx, "secondary-k");
    assert!(!reader.has(cx, LOOKUP));

    // So it does through the settings, and then it does not come back.
    reader.press(cx, "escape");
    reader.press(cx, "shift-f12");
    reader.until(cx, "the overlay", |window| {
        window.try_find(LOOKUP).is_some()
    });
    reader.press(cx, "secondary-,");
    reader.press(cx, "secondary-k");
    reader.press(cx, "escape");
    assert!(!reader.has(cx, LOOKUP));
}

/// A pull request whose commits are those of this repository.
fn pull_of(setup: &Setup) -> PullRequest {
    let id = |name: &str| -> &'static str {
        let commit = setup.repository.revparse_single(name).expect("a commit");
        Box::leak(commit.id().to_string().into_boxed_str())
    };
    let text = |line: &str| -> &'static str { Box::leak(main_rs(line).into_boxed_str()) };
    PullRequest {
        base_sha: id("main"),
        merge_base_sha: id("main"),
        head_sha: id("feature"),
        files: vec![PrFile {
            path: "src/main.rs",
            previous: None,
            status: "modified",
            old: Some(text(OLD)),
            new: Some(text(NEW)),
        }],
        ..pull_request()
    }
}

/// The pull request of `upstream`, read beside `open`.
fn read_pull(
    cx: &mut TestAppContext,
    open: Setup,
    pull: PullRequest,
    upstream: Option<PathBuf>,
) -> (Reader, GitHub) {
    let github = GitHub::serving([pull]);
    let root = open.root.path();
    let sources = ExtensionSources::at(root.join("plugins"), root.join("data"))
        .with_bundled_dir(bundled_plugins())
        .with_forge_api_base("github", github.url());
    let reader = open.open_with(sources, upstream, cx);
    open_pull_request(cx, reader.handle);
    reader.until_line(cx, NEW);
    (reader, github)
}

#[gpui_kit::test]
fn a_pull_request_of_the_open_repository_is_read_from_it(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let pull = pull_of(&setup);
    let tree = setup.tree_of("feature");
    setup
        .repository
        .remote("origin", "git@github.com:octo/proofread.git")
        .expect("a remote");
    let (reader, _github) = read_pull(cx, setup, pull, None);
    reader.define_sum(cx);
    let ask = reader.servers.last();
    assert_eq!(ask.tree.id, tree);
    assert_eq!(ask.isolation, Isolation::Required);
    assert!(ask.checkout.is_some());
    assert!(reader.servers.fetched.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn a_pull_request_of_another_repository_is_fetched_when_allowed(cx: &mut TestAppContext) {
    let upstream = Setup::new();
    let head = upstream.repository.head().unwrap();
    let head = head.peel_to_commit().unwrap();
    let (commit, tree) = (head.id().to_string(), head.tree_id().to_string());
    let open = Setup::empty();
    open.write("other.rs", "fn other() {}\n");
    open.commit("Another project");
    let (reader, _github) = read_pull(cx, open, pull_of(&upstream), Some(upstream.work()));
    *reader.servers.refused.lock().unwrap() = Some("The network is away.".to_owned());

    reader.choose_sum(cx, "f12");
    reader.until_label(cx, "proofread-code-card-words", "downloads this code");
    assert!(reader.servers.fetched.lock().unwrap().is_empty());
    reader.click(cx, "proofread-code-card-allow");
    reader.until_label(cx, PROBLEM, "The network is away.");
    assert!(reader.servers.asks().is_empty());

    *reader.servers.refused.lock().unwrap() = None;
    reader.click(cx, "proofread-code-card-retry");
    reader.until_label(cx, "proofread-code-card-path", "src/sum.rs");
    let ask = reader.servers.last();
    assert_eq!(ask.tree.id, tree);
    assert_eq!(ask.isolation, Isolation::Required);
    assert_eq!(ask.checkout, None);
    let (store, address, commits) = reader.servers.fetched.lock().unwrap()[0].clone();
    assert!(store.starts_with(reader.root.path().join("cache/pulls")));
    assert_eq!(address, "https://github.com/octo/proofread.git");
    assert_eq!(commits, [commit]);

    // A file of it is read from what was fetched.
    reader.press(cx, "enter");
    reader.until_line(cx, "pub fn sum(a: u32, b: u32) -> u32 {");
}

#[gpui_kit::test]
fn without_a_sandbox_nothing_of_a_pull_request_is_asked_for_or_fetched(cx: &mut TestAppContext) {
    let upstream = Setup::new();
    let open = Setup::empty();
    open.write("other.rs", "fn other() {}\n");
    open.commit("Another project");
    let (reader, _github) = read_pull(cx, open, pull_of(&upstream), Some(upstream.work()));
    let _ = reader.servers.languages().without_sandbox();
    reader.choose_sum(cx, "f12");
    reader.until_label(cx, PROBLEM, "only looked up in a sandbox");
    for id in [
        "proofread-code-card-allow",
        "proofread-code-card-retry",
        "proofread-code-card-settings",
    ] {
        assert!(!reader.has(cx, id), "{id} is of no use");
    }
    assert!(reader.servers.fetched.lock().unwrap().is_empty());
    assert!(reader.servers.asks().is_empty());
}

#[gpui_kit::test]
fn what_is_taken_back_is_asked_for_again(cx: &mut TestAppContext) {
    let reader = Setup::new().open(cx);
    reader.define_sum(cx);
    reader.run(cx, "Settings: Code navigation");
    let stop = |window: &Window| {
        window
            .find_all_by_role(Role::Button)
            .into_iter()
            .find(|button| {
                button
                    .label()
                    .is_some_and(|it| it.starts_with("Stop allowing"))
            })
            .map(|button| button.bounds().center())
    };
    reader.until(cx, "the allowed repository", |window| {
        stop(window).is_some()
    });
    let at = reader.frame(cx, |window| stop(window).expect("the button"));
    VisualTestContext::from_window(reader.handle, cx).simulate_click(at, Modifiers::default());
    cx.update_window(reader.handle, |_, window, cx| {
        window.render_frame(cx);
        support::close_settings(window, cx);
    })
    .expect("close the settings");
    assert!(!reader.has(cx, CARD), "its answer is gone with it");
    let repository = reader.servers.last().tree.repository;
    let stopped = reader.servers.languages().stopped();
    assert!(!stopped.is_empty(), "its servers are stopped");
    assert!(stopped.iter().all(|it| *it == repository), "{stopped:?}");
    let asked = reader.servers.asks().len();
    reader.choose_sum(cx, "f12");
    reader.until(cx, "the question", |window| {
        window.try_find("proofread-code-card-allow").is_some()
    });
    assert_eq!(reader.servers.asks().len(), asked);
}
