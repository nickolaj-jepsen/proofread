//! Which server answers for a language, and what it is given.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::Value;

use crate::process::Halt;
use crate::{Failure, Isolation, Language};

use self::environment::project_environment;

mod environment;
mod files;
mod go;
mod programs;
mod python;
mod rust;
#[cfg(all(test, target_os = "linux"))]
mod tests;
mod typescript;

/// A program to run to its end while a server is prepared. It runs isolated as
/// the server will be.
pub(crate) struct Tool {
    pub(crate) program: PathBuf,
    pub(crate) arguments: Vec<OsString>,
    /// Never the tree itself: a program may obey a file in the folder it is
    /// started in.
    pub(crate) folder: PathBuf,
    pub(crate) environment: BTreeMap<OsString, OsString>,
    pub(crate) readable: Vec<PathBuf>,
    pub(crate) writable: Vec<PathBuf>,
}

/// What a server is prepared from.
pub(crate) struct Workshop<'a> {
    /// The copy of the revision, with no link in its path.
    pub(crate) tree: &'a Path,
    /// An empty folder that goes with the server.
    pub(crate) scratch: &'a Path,
    /// A folder that stays, for this repository and language.
    pub(crate) kept: &'a Path,
    pub(crate) environment: &'a BTreeMap<OsString, OsString>,
    /// The checkout whose environment has the project's tools.
    pub(crate) checkout: Option<&'a Path>,
    /// What the reviewer chose.
    pub(crate) program: Option<&'a Path>,
    pub(crate) isolation: Isolation,
    /// For what is not run by `run`, which looks at it itself.
    pub(crate) halt: &'a Halt,
    pub(crate) run: &'a dyn Fn(Tool) -> Result<Output, String>,
}

/// How a server says that it has read the whole tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Readiness {
    /// `experimental/serverStatus` with `quiescent`.
    ServerStatus,
    /// Every `$/progress` that began has ended.
    Progress,
    /// It holds an answer back until it has read what it needs.
    Answers,
}

pub(crate) struct Launch {
    pub(crate) program: PathBuf,
    pub(crate) arguments: Vec<OsString>,
    pub(crate) environment: BTreeMap<OsString, OsString>,
    pub(crate) initialization: Value,
    /// What it is answered when it asks for `workspace/configuration`, by
    /// section; the empty name is the whole.
    pub(crate) settings: BTreeMap<String, Value>,
    pub(crate) readiness: Readiness,
    /// The folders outside the tree it reads, and those it writes.
    pub(crate) readable: Vec<PathBuf>,
    pub(crate) writable: Vec<PathBuf>,
    /// Folders that hold dependencies, each with what goes before the rest of a
    /// path in it in the name shown.
    pub(crate) outside: Vec<(PathBuf, String)>,
    /// Files of the tree, by their paths in it, to open before the first
    /// question and to leave open. A TypeScript server reads only the projects
    /// that open files belong to, and leaves the uses in others out without
    /// saying so.
    pub(crate) open: Vec<String>,
    /// Files of the tree that are part of several programs, of which the server
    /// follows each in one only.
    pub(crate) shared: Vec<String>,
    /// What its answers may miss, a sentence each.
    pub(crate) notes: Vec<String>,
}

/// Whether what a [`Failure::NoServer`] looked for is the server itself, which
/// can be chosen, and not a tool of the language that it needs.
pub fn is_server(sought: &str) -> bool {
    !matches!(sought, "rustc" | "cargo" | "go")
}

/// Says what to start for a language, once what it needs has been written to
/// the scratch folder. It may take seconds: it runs programs to their end.
pub(crate) fn prepare(language: Language, workshop: &Workshop<'_>) -> Result<Launch, Failure> {
    let (environment, note) = match workshop.checkout {
        Some(checkout) => project_environment(
            checkout,
            workshop.environment,
            workshop.isolation,
            workshop.halt,
        ),
        None => (workshop.environment.clone(), None),
    };
    let workshop = &Workshop {
        environment: &environment,
        ..*workshop
    };
    let launch = match language {
        Language::Rust => rust::prepare(workshop),
        Language::TypeScript => typescript::prepare(workshop),
        Language::Python => python::prepare(workshop),
        Language::Go => go::prepare(workshop),
    };
    match (launch, note) {
        // Where direnv is never used, that only matters when something is not there.
        (Ok(mut launch), Some(note)) if workshop.isolation == Isolation::Preferred => {
            launch.notes.push(note);
            Ok(launch)
        }
        // Then it is why nothing was found.
        (Err(Failure::NoServer { sought, .. }), Some(note)) => {
            let remedy = match (workshop.isolation, is_server(&sought)) {
                (Isolation::Preferred, _) => "",
                (Isolation::Required, true) => {
                    " Install it outside the project, or choose a program in Settings."
                }
                (Isolation::Required, false) => {
                    " Install it outside the project, or start Proofread from the project's shell."
                }
            };
            let problem = format!("{sought} was not found. {note}{remedy}");
            Err(Failure::Other(problem))
        }
        (launch, _) => launch,
    }
}

/// What to say of uses that have to do with these of the [`Launch::shared`].
pub(crate) fn note_of_shared(files: &[String]) -> String {
    format!(
        "Uses of what several programs share are only found in one of them: {}.",
        listed(files)
    )
}

/// What to say when no definition was found of a name in this file.
pub(crate) fn note_of_nothing(path: &str, text: &str) -> Option<String> {
    match Language::of_path(path)? {
        Language::Rust => rust::note_of_nothing(text),
        Language::TypeScript | Language::Python | Language::Go => None,
    }
}

/// The first few, where the empty name is the root, and how many more there are.
fn listed(names: &[String]) -> String {
    let shown = names.len().min(3);
    let named = |name: &String| match name.as_str() {
        "" => "the one at the root".to_owned(),
        name => name.to_owned(),
    };
    let mut text = names[..shown]
        .iter()
        .map(named)
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > shown {
        text.push_str(&format!(" and {} more", names.len() - shown));
    }
    text
}
