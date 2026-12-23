use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::servers::prepare;
use crate::session::{Prepare, Sessions, Times};
use crate::{Language, Progress, Question, Source};

/// The largest file whose text is shown whole.
pub const MAX_SOURCE_BYTES: usize = 512 * 1024;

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
    /// Paths of the tree whose uses are kept first when there are more than are
    /// listed. An answer is remembered for these paths alone.
    #[serde(default)]
    pub first: Vec<String>,
}

/// The servers that are running, shared by all its clones. Each is stopped a
/// while after its last question, and all of them with the last clone, which
/// waits a moment for them to be gone.
#[derive(Clone)]
pub struct Languages(Served);

#[derive(Clone)]
enum Served {
    Servers(Arc<Owner>),
    StandIn(Arc<StandIn>),
}

struct StandIn {
    answer: Box<dyn Fn(&Ask) -> Progress + Send + Sync>,
    outside: Box<ReadOutside>,
    has_sandbox: AtomicBool,
    stopped: Mutex<Vec<String>>,
}

impl StandIn {
    fn stopped(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.stopped.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

type ReadOutside = dyn Fn(&Source) -> Result<String, String> + Send + Sync;

/// The threads of the servers hold the sessions too, but not this.
struct Owner(Arc<Sessions>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Languages {
    /// Keeps the copies of revisions under `cache`, and starts programs in this
    /// environment. The sandbox is the program that `PROOFREAD_BWRAP` names, or
    /// else `bwrap` on the `PATH` of the environment.
    pub fn new(cache: PathBuf, environment: BTreeMap<OsString, OsString>) -> Self {
        // Read here: it is Proofread's own, and may have been taken out of what
        // other programs are given.
        let sandbox = std::env::var_os("PROOFREAD_BWRAP");
        Self::with(
            cache,
            environment,
            sandbox,
            Box::new(prepare),
            Times::default(),
        )
    }

    pub(crate) fn with(
        cache: PathBuf,
        environment: BTreeMap<OsString, OsString>,
        sandbox: Option<OsString>,
        prepare: Prepare,
        times: Times,
    ) -> Self {
        let sessions = Sessions::new(cache, environment, sandbox, prepare, times);
        Self(Served::Servers(Arc::new(Owner(sessions))))
    }

    /// For tests of what asks: every answer is one of these, and nothing is
    /// started or written.
    #[doc(hidden)]
    pub fn answered_by(
        answer: impl Fn(&Ask) -> Progress + Send + Sync + 'static,
        outside: impl Fn(&Source) -> Result<String, String> + Send + Sync + 'static,
    ) -> Self {
        Self(Served::StandIn(Arc::new(StandIn {
            answer: Box::new(answer),
            outside: Box::new(outside),
            has_sandbox: AtomicBool::new(true),
            stopped: Mutex::default(),
        })))
    }

    /// A stand-in on a computer that has none.
    #[doc(hidden)]
    #[must_use]
    pub fn without_sandbox(self) -> Self {
        if let Served::StandIn(it) = &self.0 {
            it.has_sandbox.store(false, Ordering::Relaxed);
        }
        self
    }

    /// The repositories a stand-in was told to stop, in order.
    #[doc(hidden)]
    pub fn stopped(&self) -> Vec<String> {
        match &self.0 {
            Served::Servers(_) => Vec::new(),
            Served::StandIn(it) => it.stopped().clone(),
        }
    }

    /// Whether [`Isolation::Required`] can be met here. The first time it runs
    /// a program to find out, so it is not for the thread that draws.
    pub fn has_sandbox(&self) -> bool {
        match &self.0 {
            Served::Servers(owner) => owner.0.has_sandbox(),
            Served::StandIn(it) => it.has_sandbox.load(Ordering::Relaxed),
        }
    }

    /// Asks, or says how far an earlier ask for the same has come. It returns
    /// at once, so it is called again until it is done. `write` puts the tree's
    /// files into an empty folder; it is called on another thread, and only
    /// when no server has them yet. A failure is given once: asking again after
    /// it tries again.
    pub fn ask(
        &self,
        ask: &Ask,
        write: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
    ) -> Progress {
        match &self.0 {
            Served::Servers(owner) => owner.0.ask(ask, Box::new(write)),
            Served::StandIn(it) => (it.answer)(ask),
        }
    }

    /// The text of a file that an answer named outside the tree.
    pub fn read_outside(&self, source: &Source) -> Result<String, String> {
        match &self.0 {
            Served::Servers(owner) => owner.0.read_outside(source),
            Served::StandIn(it) => (it.outside)(source),
        }
    }

    /// Stops the servers of this repository.
    pub fn stop(&self, repository: &str) {
        match &self.0 {
            Served::Servers(owner) => owner.0.stop(repository),
            Served::StandIn(it) => it.stopped().push(repository.to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Place, Question, Stage};

    #[test]
    fn a_stand_in_answers_without_writing_anything() {
        let languages = Languages::answered_by(
            |ask| {
                Progress::Working(Stage::Indexing(
                    u8::try_from(ask.question.place().line).ok(),
                ))
            },
            |_| Err("no".to_owned()),
        );
        let ask = Ask {
            tree: Tree {
                repository: "r".to_owned(),
                id: "t".to_owned(),
            },
            question: Question::Uses(Place {
                path: "a.rs".to_owned(),
                line: 7,
                column: 0,
            }),
            checkout: None,
            programs: BTreeMap::new(),
            isolation: Isolation::Required,
            first: Vec::new(),
        };
        let progress = languages
            .clone()
            .ask(&ask, |_| panic!("nothing is written"));
        assert_eq!(progress, Progress::Working(Stage::Indexing(Some(7))));
        let source = Source::Tree("a.rs".to_owned());
        assert_eq!(languages.read_outside(&source), Err("no".to_owned()));
        languages.stop("r");
        languages.clone().stop("s");
        assert_eq!(languages.stopped(), ["r", "s"]);
        assert!(languages.has_sandbox());
        assert!(!languages.without_sandbox().has_sandbox());
    }
}
