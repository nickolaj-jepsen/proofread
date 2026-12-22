use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Failure, Language, Progress, Question, Source};

/// One revision of one repository.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Tree {
    /// What tells the repository from others on this computer.
    pub repository: String,
    /// The id of its tree object.
    pub id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Isolation {
    /// In a sandbox where there is one.
    Preferred,
    /// Not at all where there is none.
    Required,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub tree: Tree,
    pub question: Question,
    /// The checkout whose environment has the project's tools.
    pub checkout: Option<PathBuf>,
    /// The programs the reviewer chose in place of those that are found.
    pub programs: BTreeMap<Language, PathBuf>,
    pub isolation: Isolation,
}

/// The servers that are running, shared by all its clones. Each is stopped a
/// while after its last question, and all of them with the last clone.
#[derive(Clone)]
pub struct Languages {
    _cache: Arc<PathBuf>,
}

impl Languages {
    /// Keeps the copies of revisions under `cache`, and starts programs in this
    /// environment.
    pub fn new(cache: PathBuf, _environment: BTreeMap<OsString, OsString>) -> Self {
        Self {
            _cache: Arc::new(cache),
        }
    }

    /// Asks, or says how far an earlier ask for the same has come. It returns
    /// at once, so it is called again until it is done. `write` puts the tree's
    /// files into an empty folder; it is called on another thread, and only
    /// when no server has them yet.
    pub fn ask(
        &self,
        _ask: &Ask,
        _write: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
    ) -> Progress {
        Progress::Failed(Failure::Other("Not built yet.".to_owned()))
    }

    /// The text of a file that an answer named outside the tree.
    pub fn read_outside(&self, _source: &Source) -> Result<String, String> {
        Err("Not built yet.".to_owned())
    }

    /// Stops the servers of this repository.
    pub fn stop(&self, _repository: &str) {}
}
