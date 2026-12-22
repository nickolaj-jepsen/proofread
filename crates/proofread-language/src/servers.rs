//! Which server answers for a language, and what it is given.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::Value;

use crate::{Failure, Language};

/// A program to run to its end while a server is prepared. It runs isolated as
/// the server will be.
#[allow(dead_code)]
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
#[allow(dead_code)]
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
    pub(crate) run: &'a dyn Fn(Tool) -> Result<Output, String>,
}

/// How a server says that it has read the whole tree.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Readiness {
    /// `experimental/serverStatus` with `quiescent`.
    ServerStatus,
    /// Every `$/progress` that began has ended.
    Progress,
    /// It holds an answer back until it has read what it needs.
    Answers,
}

#[allow(dead_code)]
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
    /// What its answers may miss, a sentence each.
    pub(crate) notes: Vec<String>,
}

#[allow(dead_code)]
pub(crate) fn prepare(language: Language, _workshop: &Workshop<'_>) -> Result<Launch, Failure> {
    Err(Failure::NoServer {
        language,
        sought: String::new(),
    })
}
