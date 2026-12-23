//! Questions to the servers themselves, which are not in the development shell.
//! Put them on the path and run the ignored tests:
//!
//! ```sh
//! nix shell nixpkgs#{rust-analyzer,typescript,ty,go,gopls} -c \
//!     nix develop -c cargo test -p proofread-language --test real_servers -- --ignored
//! ```

#![cfg(unix)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use proofread_language::{
    Answer, Ask, Definition, Isolation, Languages, Place, Progress, Question, Source, Tree,
};
use tempfile::TempDir;

type Files = &'static [(&'static str, &'static str)];

struct Project {
    files: Vec<(String, String)>,
    languages: Languages,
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
        let ask = Ask {
            tree: Tree {
                repository: "fixture".to_owned(),
                id: "tree".to_owned(),
            },
            question,
            checkout: None,
            programs: BTreeMap::new(),
            isolation: Isolation::Preferred,
            first: Vec::new(),
        };
        let end = Instant::now() + Duration::from_secs(180);
        loop {
            let files = self.files.clone();
            match self
                .languages
                .ask(&ask, move |folder| write(folder, &files))
            {
                Progress::Done { answer, notes } => return (answer, notes),
                Progress::Failed(failure) => panic!("{failure:?}"),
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

/// Without a sandbox, so that what is started could leave its mark.
#[test]
#[ignore = "needs rust-analyzer"]
fn a_program_that_the_repository_names_is_not_started() {
    let outside = tempfile::tempdir().unwrap();
    let mark = outside.path().join("mark");
    let program = outside.path().join("bin/rustc");
    fs::create_dir(outside.path().join("bin")).unwrap();
    fs::write(
        &program,
        format!("#!/bin/sh\necho x >> {}\n", mark.display()),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    for name in ["cargo", "rust-analyzer"] {
        fs::copy(&program, outside.path().join("bin").join(name)).unwrap();
    }
    let mut environment: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    let path = std::env::split_paths(&environment[OsStr::new("PATH")])
        .filter(|folder| !folder.join("bwrap").exists())
        .collect::<Vec<_>>();
    environment.insert("PATH".into(), std::env::join_paths(path).unwrap());
    let mut project = Project::with(RUST, environment);
    let program = program.display();
    let toolchain = outside.path().display();
    for (path, text) in [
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
                "fn main() {{ std::process::Command::new(\"{program}\").status().unwrap(); }}\n"
            ),
        ),
    ] {
        project.files.push((path.to_owned(), text));
    }

    let place = project.place("app/src/main.rs", "one.area()", "area");
    let (definition, _) = project.definition(place);

    assert_eq!(name(&definition.found.source), "shapes/src/lib.rs");
    assert!(!mark.exists());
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
