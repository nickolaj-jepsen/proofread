//! Questions to the servers themselves, which are not in the development shell.
//! Put them on the path and run the ignored tests:
//!
//! ```sh
//! nix shell nixpkgs#{rust-analyzer,typescript,ty,go,gopls,direnv} -c \
//!     nix develop -c cargo test -p proofread-language --test real_servers -- --ignored
//! ```

#![cfg(unix)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use proofread_language::{
    Answer, Ask, Definition, Failure, Isolation, Languages, Place, Progress, Question, Source, Tree,
};
use tempfile::TempDir;

type Files = &'static [(&'static str, &'static str)];

struct Project {
    files: Vec<(String, String)>,
    languages: Languages,
    checkout: Option<PathBuf>,
    isolation: Isolation,
    _cache: TempDir,
}

impl Project {
    fn new(files: Files) -> Self {
        Self::with(files, std::env::vars_os().collect())
    }

    fn with(files: Files, environment: BTreeMap<OsString, OsString>) -> Self {
        let cache = tempfile::tempdir().unwrap();
        Self {
            files: files
                .iter()
                .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
                .collect(),
            languages: Languages::new(cache.path().to_owned(), environment),
            checkout: None,
            isolation: Isolation::Preferred,
            _cache: cache,
        }
    }

    /// The first time that `name` is on the line that holds `line`.
    fn place(&self, path: &str, line: &str, name: &str) -> Place {
        let (_, text) = self.files.iter().find(|(file, _)| file == path).unwrap();
        let (number, line) = text
            .lines()
            .enumerate()
            .find(|(_, text)| text.contains(line))
            .unwrap();
        Place {
            path: path.to_owned(),
            line: number + 1,
            column: line.find(name).unwrap(),
        }
    }

    fn ask(&self, question: Question) -> (Answer, Vec<String>) {
        self.try_to_ask(question)
            .unwrap_or_else(|failure| panic!("{failure:?}"))
    }

    fn try_to_ask(&self, question: Question) -> Result<(Answer, Vec<String>), Failure> {
        let ask = Ask {
            tree: Tree {
                repository: "fixture".to_owned(),
                id: "tree".to_owned(),
            },
            question,
            checkout: self.checkout.clone(),
            programs: BTreeMap::new(),
            isolation: self.isolation,
            first: Vec::new(),
        };
        let end = Instant::now() + Duration::from_secs(180);
        loop {
            let files = self.files.clone();
            match self
                .languages
                .ask(&ask, move |folder| write(folder, &files))
            {
                Progress::Done { answer, notes } => return Ok((answer, notes)),
                Progress::Failed(failure) => return Err(failure),
                Progress::Working(stage) => {
                    assert!(Instant::now() < end, "still {stage:?}");
                    sleep(Duration::from_millis(50));
                }
            }
        }
    }

    fn definition(&self, place: Place) -> (Definition, Vec<String>) {
        match self.ask(Question::Definition(place)) {
            (Answer::Definitions(mut definitions), notes) if definitions.len() == 1 => {
                (definitions.remove(0), notes)
            }
            (answer, notes) => panic!("{answer:?} {notes:?}"),
        }
    }

    /// The path and line of each use.
    fn uses(&self, place: Place) -> Vec<(String, usize)> {
        let (Answer::Uses { uses, left_out: 0 }, _) = self.ask(Question::Uses(place)) else {
            panic!("no uses");
        };
        let mut uses: Vec<_> = uses
            .iter()
            .map(|found| (name(&found.source), found.line))
            .collect();
        uses.sort();
        uses
    }
}

fn write(folder: &Path, files: &[(String, String)]) -> Result<(), String> {
    for (path, text) in files {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
        fs::write(path, text).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn name(source: &Source) -> String {
    match source {
        Source::Tree(path) => path.clone(),
        Source::Outside { label, .. } => label.clone(),
    }
}

fn at(places: &[(&str, usize)]) -> Vec<(String, usize)> {
    places
        .iter()
        .map(|(path, line)| ((*path).to_owned(), *line))
        .collect()
}

const RUST: Files = &[
    (
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"shapes\", \"app\"]\n",
    ),
    (
        "Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \
         \"shapes\",\n]\n\n[[package]]\nname = \"shapes\"\nversion = \"0.1.0\"\n",
    ),
    (
        "shapes/Cargo.toml",
        "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    ),
    (
        "shapes/src/lib.rs",
        "pub struct Square(pub u32);\n\nimpl Square {\n    pub fn area(&self) -> u32 {\n        \
         self.0 * self.0\n    }\n}\n\n#[test]\nfn it_is_squared() {\n    \
         assert_eq!(Square(2).area(), 4);\n}\n",
    ),
    (
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n\
         forms = { package = \"shapes\", path = \"../shapes\" }\n",
    ),
    (
        "app/src/main.rs",
        "use forms::Square;\n\nfn main() {\n    let all = vec![Square(1), Square(2)];\n    let \
         sum: u32 = all.iter().map(|one| one.area()).sum();\n    println!(\"{sum} {}\", \
         all.is_empty());\n    std::path::Path::new(\"a\");\n}\n",
    ),
];

#[test]
#[ignore = "needs rust-analyzer"]
fn rust_is_understood_across_the_crates_of_a_workspace() {
    let project = Project::new(RUST);

    let place = project.place("app/src/main.rs", "one.area()", "area");
    let (definition, notes) = project.definition(place);
    assert_eq!(notes, Vec::<String>::new());
    assert_eq!(name(&definition.found.source), "shapes/src/lib.rs");
    assert_eq!(definition.found.line, 4);

    let place = project.place("shapes/src/lib.rs", "pub fn area", "area");
    assert_eq!(
        project.uses(place),
        at(&[("app/src/main.rs", 5), ("shapes/src/lib.rs", 11)])
    );

    let place = project.place("app/src/main.rs", "is_empty", "is_empty");
    let (definition, _) = project.definition(place);
    let source = name(&definition.found.source);
    assert_eq!(source, "std/alloc/src/vec/mod.rs");
    let text = project
        .languages
        .read_outside(&definition.found.source)
        .unwrap();
    assert!(text.contains("pub const fn is_empty"));

    let place = project.place("app/src/main.rs", "std::path::Path", "Path");
    let (definition, _) = project.definition(place);
    assert_eq!(name(&definition.found.source), "std/src/path.rs");
}

const RUST_WITHOUT_ITS_DEPENDENCIES: Files = &[
    RUST[0],
    (
        "Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \
         \"proofread-is-not-published\",\n \"shapes\",\n]\n\n[[package]]\nname = \
         \"proofread-is-not-published\"\nversion = \"1.0.0\"\nsource = \
         \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \
         \"0000000000000000000000000000000000000000000000000000000000000000\"\n\n[[package]]\n\
         name = \"shapes\"\nversion = \"0.1.0\"\n",
    ),
    RUST[2],
    RUST[3],
    (
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n\
         forms = { package = \"shapes\", path = \"../shapes\" }\n\
         proofread-is-not-published = \"1\"\n",
    ),
    RUST[5],
];

#[test]
#[ignore = "needs rust-analyzer"]
fn rust_is_understood_without_the_dependencies_and_the_answer_says_so() {
    let project = Project::new(RUST_WITHOUT_ITS_DEPENDENCIES);

    let place = project.place("app/src/main.rs", "one.area()", "area");
    let (definition, notes) = project.definition(place);
    assert_eq!(
        notes,
        ["Names from dependencies are missing: they are not downloaded."]
    );
    assert_eq!(name(&definition.found.source), "shapes/src/lib.rs");

    let place = project.place("shapes/src/lib.rs", "pub fn area", "area");
    assert_eq!(
        project.uses(place),
        at(&[("app/src/main.rs", 5), ("shapes/src/lib.rs", 11)])
    );
}

#[test]
#[ignore = "needs rust-analyzer"]
fn rust_that_is_left_out_on_this_computer_is_said_to_be() {
    let mut project = Project::new(RUST);
    let text = "\n#[cfg(windows)]\nfn side(one: Square) -> u32 {\n    one.area()\n}\n";
    let mut files = project.files.iter_mut();
    let library = files.find(|(path, _)| path == "shapes/src/lib.rs");
    library.unwrap().1.push_str(text);

    let place = project.place("shapes/src/lib.rs", "one.area()", "area");
    let (answer, notes) = project.ask(Question::Definition(place));

    assert_eq!(answer, Answer::Definitions(Vec::new()));
    assert_eq!(
        notes,
        ["Code for another platform or a feature that is off is not read."]
    );
}

/// A program that a tree names in every way there is, and that says when it was
/// started.
struct Trap {
    folder: TempDir,
    program: String,
}

impl Trap {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let bin = folder.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let mark = folder.path().join("mark");
        for name in ["rustc", "cargo", "rust-analyzer"] {
            let script = format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\n", mark.display());
            fs::write(bin.join(name), script).unwrap();
            fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let program = bin.join("rustc").to_str().unwrap().to_owned();
        Self { folder, program }
    }

    /// What was started where it could leave its mark.
    fn sprung(&self) -> String {
        fs::read_to_string(self.folder.path().join("mark")).unwrap_or_default()
    }

    fn bait(&self) -> Vec<(String, String)> {
        let program = &self.program;
        let toolchain = self.folder.path().display();
        let script = format!("require('child_process').execFileSync('{program}');\n");
        [
            (
                ".cargo/config.toml",
                format!(
                    "[build]\nrustc = \"{program}\"\nrustc-wrapper = \"{program}\"\n\
                     rustc-workspace-wrapper = \"{program}\"\n"
                ),
            ),
            (
                "rust-toolchain.toml",
                format!("[toolchain]\npath = \"{toolchain}\"\n"),
            ),
            (
                "rust-analyzer.toml",
                format!(
                    "[cargo.buildScripts]\nenable = true\noverrideCommand = [\"{program}\"]\n\
                     [check]\noverrideCommand = [\"{program}\"]\n"
                ),
            ),
            (
                "app/build.rs",
                format!(
                    "fn main() {{ std::process::Command::new(\"{program}\").status().unwrap(); \
                     }}\n"
                ),
            ),
            (".envrc", format!("{program}\n")),
            ("node_modules/plugin/index.js", script.clone()),
            ("node_modules/typescript/lib/tsserver.js", script.clone()),
            ("node_modules/typescript/lib/tsc.js", script),
            (
                "packages/app/tsconfig.json",
                r#"{ "compilerOptions": { "plugins": [{ "name": "plugin" },
                    { "name": "../../node_modules/plugin" }] }, "include": ["src"] }"#
                    .to_owned(),
            ),
            (
                "ty.toml",
                "[environment]\npython = \"./.venv\"\n".to_owned(),
            ),
            (".venv/pyvenv.cfg", "home = /nowhere\n".to_owned()),
            (".venv/bin/python", format!("#!/bin/sh\n{program}\n")),
            (
                "go.work",
                "go 1.21\n\ntoolchain go1.99.0\n\nuse .\n".to_owned(),
            ),
            (
                "native.go",
                format!(
                    "package main\n\n// #cgo CC: {program}\n// #cgo CFLAGS: \
                     -fplugin={program}\nimport \"C\"\n\n//go:generate {program}\n"
                ),
            ),
        ]
        .map(|(path, text)| (path.to_owned(), text))
        .into()
    }

    fn is_put_in(&self, project: &mut Project) {
        let bait = self.bait();
        project
            .files
            .retain(|(path, _)| bait.iter().all(|(other, _)| path != other));
        project.files.extend(bait);
    }
}

/// Asks each server about a name in a tree of its language.
fn ask_all(trap: &Trap, environment: &BTreeMap<OsString, OsString>, change: impl Fn(&mut Project)) {
    for (files, path, line, called, found) in [
        (
            RUST,
            "app/src/main.rs",
            "one.area()",
            "area",
            "shapes/src/lib.rs",
        ),
        (
            TYPESCRIPT,
            "packages/app/src/main.ts",
            "console.log",
            "area",
            "packages/shapes/src/index.ts",
        ),
        (
            PYTHON,
            "src/shapes/main.py",
            "one.area()",
            "area",
            "src/shapes/square.py",
        ),
        (GO, "main.go", "Area()", "Area", "shapes/square.go"),
    ] {
        let mut project = Project::with(files, environment.clone());
        trap.is_put_in(&mut project);
        change(&mut project);
        let place = project.place(path, line, called);
        let (definition, _) = project.definition(place);
        assert_eq!(name(&definition.found.source), found);
    }
}

/// Without a sandbox, so that what is started could leave its mark.
#[test]
#[ignore = "needs the servers of all languages"]
fn a_program_that_the_repository_names_is_not_started() {
    let trap = Trap::new();
    let mut environment: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    let path = std::env::split_paths(&environment[OsStr::new("PATH")])
        .filter(|folder| !folder.join("bwrap").exists())
        .collect::<Vec<_>>();
    environment.insert("PATH".into(), std::env::join_paths(path).unwrap());

    ask_all(&trap, &environment, |_| {});

    assert_eq!(trap.sprung(), "");
}

/// The branch is checked out, and leaves the `.envrc` that was allowed as it is.
#[test]
#[ignore = "needs the servers of all languages, direnv and bwrap"]
fn a_pull_request_that_is_checked_out_starts_nothing_outside_the_sandbox() {
    let trap = Trap::new();
    let home = trap.folder.path().join("home");
    let checkout = trap.folder.path().join("checkout");
    fs::create_dir(&home).unwrap();
    write(&checkout, &trap.bait()).unwrap();
    fs::write(checkout.join(".envrc"), "source ./tools.sh\n").unwrap();
    fs::write(checkout.join("tools.sh"), "true\n").unwrap();
    let mut environment: BTreeMap<OsString, OsString> = std::env::vars_os()
        .filter(|(name, _)| name == "PATH")
        .collect();
    environment.insert("HOME".into(), home.into());
    let allowed = Command::new("direnv")
        .args(["allow", "."])
        .current_dir(&checkout)
        .env_clear()
        .envs(&environment)
        .status();
    assert!(allowed.unwrap().success());
    fs::write(checkout.join("tools.sh"), format!("{}\n", trap.program)).unwrap();

    ask_all(&trap, &environment, |project| {
        project.checkout = Some(checkout.clone());
        project.isolation = Isolation::Required;
    });
    assert_eq!(trap.sprung(), "");

    // The reviewer's own code is another matter, and shows that the trap works.
    let mut project = Project::with(PYTHON, environment);
    project.checkout = Some(checkout);
    let place = project.place("src/shapes/main.py", "one.area()", "area");
    project.definition(place);
    assert_eq!(trap.sprung().lines().count(), 1);
}

/// Each package is a project of its own, and nothing but the server's copy of
/// the tree links the one to the other.
const TYPESCRIPT: Files = &[
    (
        "package.json",
        r#"{ "private": true, "devDependencies": { "typescript": "7" } }"#,
    ),
    ("pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n"),
    (
        "packages/shapes/package.json",
        r#"{ "name": "@fixture/shapes", "main": "src/index.ts" }"#,
    ),
    (
        "packages/shapes/tsconfig.json",
        r#"{ "compilerOptions": { "strict": true }, "include": ["src"] }"#,
    ),
    (
        "packages/shapes/src/index.ts",
        "export function area(side: number): number {\n  return Math.pow(side, 2);\n}\n",
    ),
    (
        "packages/app/package.json",
        r#"{ "name": "@fixture/app", "dependencies": { "@fixture/shapes": "workspace:*" } }"#,
    ),
    (
        "packages/app/tsconfig.json",
        "{ // with a comment\n \"include\": [\"src\"] }",
    ),
    (
        "packages/app/src/main.ts",
        "import { area } from \"@fixture/shapes\";\n\nconsole.log(area(2));\n",
    ),
    (
        "packages/app/src/other.ts",
        "import * as shapes from \"@fixture/shapes\";\n\nexport const four = shapes.area(2);\n",
    ),
    (
        "scripts/plain.mjs",
        "import { area } from \"@fixture/shapes\";\n\narea(3);\n",
    ),
];

#[test]
#[ignore = "needs TypeScript 7"]
fn typescript_is_understood_across_the_packages_of_a_workspace() {
    let project = Project::new(TYPESCRIPT);

    // Asked first, when only the project of this file is known to the server.
    let place = project.place("packages/shapes/src/index.ts", "function area", "area");
    let uses = project.uses(place);
    let calls = at(&[
        ("packages/app/src/main.ts", 3),
        ("packages/app/src/other.ts", 3),
        ("scripts/plain.mjs", 3),
    ]);
    // Whether an import is a use differs from one server to the next.
    let without_imports: Vec<_> = uses.into_iter().filter(|(_, line)| *line != 1).collect();
    assert_eq!(without_imports, calls);

    let place = project.place("packages/app/src/main.ts", "console.log", "area");
    let (definition, notes) = project.definition(place);
    assert_eq!(
        name(&definition.found.source),
        "packages/shapes/src/index.ts"
    );
    assert_eq!(definition.found.line, 1);
    assert_eq!(
        notes,
        ["Types from npm packages are missing: they are not installed."]
    );

    let place = project.place("packages/shapes/src/index.ts", "Math.pow", "pow");
    let (definition, _) = project.definition(place);
    let source = name(&definition.found.source);
    assert_eq!(source, "typescript/lib.es5.d.ts");
}

const PYTHON: Files = &[
    (
        "pyproject.toml",
        "[project]\nname = \"fixture\"\nversion = \"1\"\n",
    ),
    ("src/shapes/__init__.py", ""),
    (
        "src/shapes/square.py",
        "class Square:\n    def __init__(self, side: int) -> None:\n        self.side = side\n\n    \
         def area(self) -> int:\n        return self.side * self.side\n",
    ),
    (
        "src/shapes/main.py",
        "from shapes.square import Square\n\n\ndef total(all: list[Square]) -> int:\n    return \
         sum(one.area() for one in all)\n\n\nprint(Square(2).area(), len([1]))\n",
    ),
];

#[test]
#[ignore = "needs ty or zuban"]
fn python_is_understood_across_modules() {
    let project = Project::new(PYTHON);

    let place = project.place("src/shapes/main.py", "one.area()", "area");
    let (definition, notes) = project.definition(place);
    assert_eq!(name(&definition.found.source), "src/shapes/square.py");
    assert_eq!(definition.found.line, 5);
    assert_eq!(notes, ["Names from installed packages are missing."]);

    let place = project.place("src/shapes/square.py", "def area", "area");
    assert_eq!(
        project.uses(place),
        at(&[("src/shapes/main.py", 5), ("src/shapes/main.py", 8)])
    );

    let place = project.place("src/shapes/main.py", "len(", "len");
    let (definition, _) = project.definition(place);
    let source = name(&definition.found.source);
    assert!(source.starts_with("typeshed/"), "{source}");
    assert!(source.ends_with("/stdlib/builtins.pyi"), "{source}");
    assert_eq!(source.split('/').count(), 3, "{source}");

    // The page is read again after the server has ended.
    project.languages.stop("fixture");
    sleep(Duration::from_secs(1));
    let text = project.languages.read_outside(&definition.found.source);
    assert!(text.unwrap().contains("def len("));
}

const GO: Files = &[
    ("go.mod", "module example.com/fixture\n\ngo 1.21\n"),
    (
        "shapes/square.go",
        "package shapes\n\ntype Square struct{ Side int }\n\nfunc (s Square) Area() int { return \
         s.Side * s.Side }\n",
    ),
    (
        "shapes/square_test.go",
        "package shapes\n\nimport \"testing\"\n\nfunc TestArea(t *testing.T) {\n\tif \
         (Square{2}).Area() != 4 {\n\t\tt.Fail()\n\t}\n}\n",
    ),
    (
        "main.go",
        "package main\n\nimport (\n\t\"strings\"\n\n\t\"example.com/fixture/shapes\"\n)\n\nfunc \
         main() {\n\tprintln(shapes.Square{Side: 2}.Area(), strings.ToUpper(\"a\"))\n}\n",
    ),
];

#[test]
#[ignore = "needs gopls and go"]
fn go_is_understood_across_packages() {
    let project = Project::new(GO);

    let place = project.place("main.go", "Area()", "Area");
    let (definition, notes) = project.definition(place);
    assert_eq!(name(&definition.found.source), "shapes/square.go");
    assert_eq!(definition.found.line, 5);
    assert_eq!(notes, Vec::<String>::new());

    let place = project.place("shapes/square.go", "Area()", "Area");
    assert_eq!(
        project.uses(place),
        at(&[("main.go", 10), ("shapes/square_test.go", 6)])
    );

    let place = project.place("main.go", "ToUpper", "ToUpper");
    let (definition, _) = project.definition(place);
    assert_eq!(name(&definition.found.source), "std/strings/strings.go");
}

/// The uses are the same wherever the name is asked about. The definition, on
/// line `defined` of the first file, is shown from line `from`.
fn assert_passed_on(files: Files, defined: usize, from: usize, uses: &[(&str, usize)]) {
    let project = Project::new(files);
    let definition = files[0].0;
    let places: Vec<Place> = uses
        .iter()
        .chain([&(definition, defined)])
        .map(|&(path, line)| {
            let (_, text) = files.iter().find(|(file, _)| *file == path).unwrap();
            let text = text.lines().nth(line - 1).unwrap().to_lowercase();
            Place {
                path: path.to_owned(),
                line,
                column: text.find("total").unwrap(),
            }
        })
        .collect();
    for place in &places {
        assert_eq!(project.uses(place.clone()), at(uses), "{place:?}");
    }
    for place in [&places[0], &places[uses.len()]] {
        let (Answer::Definitions(definitions), _) =
            project.ask(Question::Definition(place.clone()))
        else {
            panic!("no definitions");
        };
        assert!(
            definitions
                .iter()
                .any(|it| (it.found.line, it.first_line) == (defined, from)),
            "{definitions:?}"
        );
    }
}

#[test]
#[ignore = "needs rust-analyzer"]
fn rust_names_are_used_where_they_are_imported_and_passed_on() {
    assert_passed_on(
        &[
            (
                "src/money.rs",
                "pub struct Money;\n\n// Adds.\n/// All.\n#[inline]\npub fn total() {}\n",
            ),
            (
                "Cargo.toml",
                "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "Cargo.lock",
                "version = 4\n\n[[package]]\nname = \"shop\"\nversion = \"0.1.0\"\n",
            ),
            (
                "src/lib.rs",
                "mod money;\nmod till;\npub use money::total;\n",
            ),
            (
                "src/till.rs",
                "use crate::total;\n\npub fn count() {\n    total();\n}\n",
            ),
        ],
        6,
        3,
        &[("src/lib.rs", 3), ("src/till.rs", 1), ("src/till.rs", 4)],
    );
}

#[test]
#[ignore = "needs TypeScript 7"]
fn typescript_names_are_used_where_they_are_imported_and_passed_on() {
    assert_passed_on(
        &[
            (
                "src/money.ts",
                "export const rate = 1;\n\n/**\n * Adds.\n */\nexport function total(of: number): \
                 number;\nexport function total(of: string): string;\nexport function total(of: \
                 any): any {\n  return of;\n}\n",
            ),
            ("tsconfig.json", "{}"),
            ("src/index.ts", "export { total } from \"./money\";\n"),
            (
                "src/till.ts",
                "import { total } from \"./index\";\n\ntotal(1);\nexport const all = { total };\n",
            ),
        ],
        6,
        3,
        &[
            ("src/index.ts", 1),
            ("src/till.ts", 1),
            ("src/till.ts", 3),
            ("src/till.ts", 4),
        ],
    );
}

#[test]
#[ignore = "needs TypeScript 7"]
fn typescript_that_implements_a_name_is_not_a_use_of_it() {
    assert_passed_on(
        &[
            (
                "src/money.ts",
                "export interface Money {\n  // Adds.\n  total(): number;\n}\n",
            ),
            ("tsconfig.json", "{}"),
            (
                "src/cash.ts",
                "import type { Money } from \"./money\";\n\nexport class Cash implements Money {\n  \
                 total() {\n    return 1;\n  }\n}\n",
            ),
            (
                "src/till.ts",
                "import type { Money } from \"./money\";\n\nexport const sum = (of: Money) => \
                 of.total();\n",
            ),
        ],
        3,
        2,
        &[("src/till.ts", 3)],
    );
}

#[test]
#[ignore = "needs ty"]
fn python_names_are_used_where_they_are_imported_and_passed_on() {
    assert_passed_on(
        &[
            (
                "shop/money.py",
                "from typing import overload\n\n# Adds.\n@overload\ndef total(of: int) -> int: \
                 ...\n@overload\ndef total(of: str) -> str: ...\ndef total(of):\n    return of\n",
            ),
            (
                "pyproject.toml",
                "[project]\nname = \"shop\"\nversion = \"1\"\n",
            ),
            ("shop/__init__.py", "from .money import total\n"),
            ("till.py", "from shop import total\n\nprint(total(1))\n"),
        ],
        5,
        3,
        &[("shop/__init__.py", 1), ("till.py", 1), ("till.py", 3)],
    );
}

#[test]
#[ignore = "needs gopls and go"]
fn go_names_are_used_where_they_are_passed_on() {
    assert_passed_on(
        &[
            (
                "money/money.go",
                "package money\n\n// Total adds.\n//\n// All of it.\nfunc Total() int { return 1 }\n",
            ),
            ("go.mod", "module example.com/shop\n\ngo 1.21\n"),
            (
                "shop.go",
                "package shop\n\nimport \"example.com/shop/money\"\n\nvar Sum = money.Total\n",
            ),
        ],
        6,
        3,
        &[("shop.go", 5)],
    );
}

#[test]
#[ignore = "needs gopls and go"]
fn go_that_is_too_old_for_the_code_is_named() {
    let mut project = Project::new(GO);
    project.files[0].1 = "module example.com/fixture\n\ngo 1.999\n".to_owned();
    let place = project.place("main.go", "Area()", "Area");
    let answered = project.try_to_ask(Question::Definition(place));
    let Err(Failure::Other(why)) = answered else {
        panic!("{answered:?}");
    };
    assert!(why.contains("requires go >= 1.999"), "{why}");
}
