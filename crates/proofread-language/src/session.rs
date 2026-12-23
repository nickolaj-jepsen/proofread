//! The servers that run, and the questions they are asked. Each has a thread
//! that starts it, waits for questions and ends it.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::answers::{Surroundings, answer, open, read_bytes};
use crate::client::{Client, Patience, Start, Trouble};
use crate::folders::{Folder, Kept, Slot, clear_kept, create_private, plain, short_name};
use crate::process::{Halt, run_to_end};
use crate::sandbox::{Confined, Environment, Sandbox, command, environment_for};
use crate::servers::{Launch, Tool, Workshop};
use crate::service::MAX_SOURCE_BYTES;
use crate::{Answer, Ask, Failure, Isolation, Language, Progress, Question, Source, Stage, Tree};

const MOST_SERVERS: usize = 2;
const MOST_AT_ONCE: usize = 4;
const MOST_ANSWERS: usize = 200;
const MOST_OPEN: usize = 5000;

pub(crate) type Write = Box<dyn FnOnce(&Path) -> Result<(), String> + Send>;
pub(crate) type Prepare =
    Box<dyn Fn(Language, &Workshop<'_>) -> Result<Launch, Failure> + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Times {
    /// How long a server stays after it was last asked something.
    pub(crate) idle: Duration,
    /// How long nobody has to come back for an answer to be taken not to want
    /// it any more, when another server needs the room.
    pub(crate) abandoned: Duration,
    /// For a program that is run while a server is prepared.
    pub(crate) tool: Duration,
    pub(crate) patience: Patience,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            idle: Duration::from_mins(5),
            abandoned: Duration::from_secs(10),
            tool: Duration::from_mins(1),
            patience: Patience::default(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    tree: Tree,
    language: Language,
    isolation: Isolation,
    program: Option<PathBuf>,
}

pub(crate) struct Sessions {
    cache: PathBuf,
    environment: Environment,
    chosen_sandbox: Option<OsString>,
    prepare: Prepare,
    times: Times,
    state: Mutex<State>,
    changed: Condvar,
    /// With the last clone gone nothing is given time any more.
    closing: Halt,
    slot: Mutex<Option<Arc<Slot>>>,
    sandbox: Mutex<Option<Option<Sandbox>>>,
}

#[derive(Default)]
struct State {
    /// A server that is told to end is taken out at once.
    sessions: HashMap<Key, Session>,
    /// Until they are asked for, with when each came.
    failures: HashMap<(Key, Question), (Instant, Failure)>,
    /// The copies that are used, or being removed.
    copies: HashMap<Tree, std::sync::Weak<Copy>>,
    /// The folders that hold dependencies, of every server there has been.
    outside: HashSet<PathBuf>,
    servers: usize,
    threads: usize,
    next: u64,
}

struct Session {
    number: u64,
    halt: Halt,
    stage: Stage,
    client: Option<Arc<Client>>,
    has_server: bool,
    asked: Instant,
    waiting: Vec<Question>,
    asking: HashSet<Question>,
    answers: HashMap<Question, (Answer, Vec<String>)>,
    /// Those of the answers that nobody has had yet.
    uncollected: HashSet<Question>,
    over: Option<String>,
}

impl Session {
    fn stage(&self) -> Stage {
        self.client
            .as_ref()
            .map_or_else(|| self.stage.clone(), |client| client.stage())
    }

    fn is_busy(&self) -> bool {
        !self.waiting.is_empty() || !self.asking.is_empty()
    }

    fn is_waited_for(&self) -> bool {
        self.is_busy() || !self.uncollected.is_empty()
    }
}

/// The files of one revision, for every server that reads it.
struct Copy {
    tree: PathBuf,
    is_written: AtomicBool,
    writing: Mutex<()>,
    folder: Folder,
}

/// Which session a thread is of.
struct Own {
    key: Key,
    number: u64,
    halt: Halt,
    checkout: Option<PathBuf>,
}

/// Dropped once the server is gone, the inner folder first.
#[derive(Default)]
struct Held {
    kept: Option<Kept>,
    scratch: Option<Folder>,
    copy: Option<Arc<Copy>>,
}

struct Permit<'a>(&'a Sessions);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.state().servers -= 1;
        self.0.changed.notify_all();
    }
}

impl Sessions {
    pub(crate) fn new(
        cache: PathBuf,
        environment: Environment,
        chosen_sandbox: Option<OsString>,
        prepare: Prepare,
        times: Times,
    ) -> Arc<Self> {
        let sessions = Arc::new(Self {
            cache,
            environment,
            chosen_sandbox,
            prepare,
            times,
            state: Mutex::default(),
            changed: Condvar::new(),
            closing: Halt::default(),
            slot: Mutex::default(),
            sandbox: Mutex::default(),
        });
        // Nothing is made before it is needed, but what others left is removed.
        if ["trees", "kept"]
            .iter()
            .any(|folder| sessions.cache.join(folder).exists())
        {
            sessions.state().threads += 1;
            let clearing = Arc::clone(&sessions);
            let started = std::thread::Builder::new()
                .name("language-leftovers".to_owned())
                .spawn(move || {
                    if clearing.cache.join("trees").exists() {
                        clearing.slot().ok();
                    }
                    clear_kept(&clearing.cache);
                    clearing.leave_thread();
                });
            if started.is_err() {
                sessions.leave_thread();
            }
        }
        sessions
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, time)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    fn leave_thread(&self) {
        self.state().threads -= 1;
        self.changed.notify_all();
    }

    fn slot(&self) -> Result<Arc<Slot>, String> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = &*slot {
            return Ok(Arc::clone(slot));
        }
        Ok(Arc::clone(slot.insert(Slot::claim(&self.cache)?)))
    }

    fn sandbox(&self) -> Option<Sandbox> {
        self.sandbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| Sandbox::find(&self.environment, self.chosen_sandbox.as_deref()))
            .clone()
    }

    pub(crate) fn has_sandbox(&self) -> bool {
        self.sandbox().is_some()
    }

    pub(crate) fn ask(self: &Arc<Self>, ask: &Ask, write: Write) -> Progress {
        let question = &ask.question;
        let Some(language) = Language::of_path(&question.place().path) else {
            return Progress::Failed(Failure::Other(
                "Names in this kind of file can't be looked up.".to_owned(),
            ));
        };
        let key = Key {
            tree: ask.tree.clone(),
            language,
            isolation: ask.isolation,
            program: ask.programs.get(&language).cloned(),
        };
        let mut state = self.state();
        // Whoever waits for one comes for it at once: an older one says nothing of
        // how things are now.
        if let Some((when, failure)) = state.failures.remove(&(key.clone(), question.clone()))
            && when.elapsed() < self.times.abandoned
        {
            return Progress::Failed(failure);
        }
        if let Some(session) = state.sessions.get_mut(&key) {
            session.asked = Instant::now();
            if let Some((answer, notes)) = session.answers.get(question) {
                session.uncollected.remove(question);
                return Progress::Done {
                    answer: answer.clone(),
                    notes: notes.clone(),
                };
            }
            if !session.asking.contains(question) && !session.waiting.contains(question) {
                session.waiting.push(question.clone());
                self.changed.notify_all();
            }
            return Progress::Working(session.stage());
        }
        state.next += 1;
        let own = Own {
            key: key.clone(),
            number: state.next,
            halt: Halt::default(),
            checkout: ask.checkout.clone(),
        };
        let session = Session {
            number: own.number,
            halt: own.halt.clone(),
            stage: Stage::WritingFiles,
            client: None,
            has_server: false,
            asked: Instant::now(),
            waiting: vec![question.clone()],
            asking: HashSet::new(),
            answers: HashMap::new(),
            uncollected: HashSet::new(),
            over: None,
        };
        state.sessions.insert(key.clone(), session);
        state.threads += 1;
        let sessions = Arc::clone(self);
        let started = std::thread::Builder::new()
            .name(format!("language-{}", language.token()))
            .spawn(move || sessions.run(&own, write));
        if let Err(error) = started {
            state.sessions.remove(&key);
            state.threads -= 1;
            return Progress::Failed(Failure::Other(format!(
                "The language server could not be started: {error}."
            )));
        }
        Progress::Working(Stage::WritingFiles)
    }

    fn run(self: &Arc<Self>, own: &Own, write: Write) {
        let mut held = Held::default();
        let served = catch_unwind(AssertUnwindSafe(|| self.serve(own, write, &mut held)))
            .unwrap_or_else(|_| Err(broken()));
        {
            let mut state = self.state();
            if let Some(session) = state.own(own)
                && let Err(failure) = served
            {
                let unanswered: Vec<_> = session
                    .waiting
                    .drain(..)
                    .chain(session.asking.drain())
                    .collect();
                state.sessions.remove(&own.key);
                state.fail(&own.key, unanswered, &failure);
            }
        }
        self.changed.notify_all();
        drop(held);
        self.leave_thread();
    }

    /// Until it is told to stop, or is not asked anything for long.
    fn serve(self: &Arc<Self>, own: &Own, write: Write, held: &mut Held) -> Result<(), Failure> {
        let sandbox = self.sandbox();
        if sandbox.is_none() && own.key.isolation == Isolation::Required {
            return Err(Failure::NoSandbox);
        }
        let slot = self.slot().map_err(Failure::Other)?;
        // Before the files are written, or every revision that was only passed
        // by would be.
        let Some(_permit) = self.wait_for_room(own) else {
            return Ok(());
        };
        let copy = self.copy(&slot, &own.key.tree).map_err(Failure::Other)?;
        held.copy = Some(Arc::clone(&copy));
        copy.write(write).map_err(Failure::Other)?;
        match self.state().own(own) {
            Some(session) => session.stage = Stage::Starting,
            None => return Ok(()),
        }
        let token = own.key.language.token();
        let scratch = Folder::claim(&slot, copy.folder.path(), token).map_err(Failure::Other)?;
        let scratch_path = scratch.path().to_owned();
        held.scratch = Some(scratch);
        let kept = Kept::claim(&self.cache, &own.key.tree.repository, token);
        let kept = held.kept.insert(kept.map_err(Failure::Other)?).path();
        let shelter = Shelter {
            sandbox: sandbox.as_ref(),
            environment: &self.environment,
            tree: &copy.tree,
            scratch: &scratch_path,
            kept,
        };
        let launch = (self.prepare)(
            own.key.language,
            &Workshop {
                tree: &copy.tree,
                scratch: &scratch_path,
                kept,
                environment: &self.environment,
                checkout: own.checkout.as_deref(),
                program: own.key.program.as_deref(),
                isolation: own.key.isolation,
                halt: &own.halt,
                run: &|tool| shelter.run(tool, self.times.tool, &own.halt),
            },
        );
        if own.halt.is_set() {
            return Ok(());
        }
        let launch = launch?;
        let around = Arc::new(self.surroundings(&copy.tree, &launch));
        let client = match self.start(own, &shelter, launch, &around) {
            Ok(client) => client,
            Err(Trouble::Halted) => return Ok(()),
            Err(Trouble::Over(why) | Trouble::Refused(why)) => return Err(Failure::Other(why)),
        };
        let mut askers = Vec::new();
        let served = self.answer_all(own, &client, &around, &mut askers);
        // One that failed has nothing left to put in order.
        let hurry = if served.is_ok() {
            self.closing.clone()
        } else {
            Halt::already()
        };
        client.end(&hurry);
        for asker in askers {
            asker.join().ok();
        }
        served
    }

    fn copy(&self, slot: &Arc<Slot>, tree: &Tree) -> Result<Arc<Copy>, String> {
        let mut state = self.state();
        state.copies.retain(|_, copy| copy.strong_count() > 0);
        if let Some(copy) = state.copies.get(tree).and_then(std::sync::Weak::upgrade) {
            return Ok(copy);
        }
        // Named for the repository and not for the revision, so that the next
        // one is often at the same place.
        let folder = Folder::claim(slot, slot.folder(), &short_name(&tree.repository))?;
        let copy = Arc::new(Copy {
            tree: folder.path().join("tree"),
            is_written: AtomicBool::new(false),
            writing: Mutex::default(),
            folder,
        });
        state.copies.insert(tree.clone(), Arc::downgrade(&copy));
        Ok(copy)
    }

    fn surroundings(&self, tree: &Path, launch: &Launch) -> Surroundings {
        let real = |folder: &Path| std::fs::canonicalize(folder).ok().map(plain);
        let home = ["HOME", "USERPROFILE"]
            .iter()
            .find_map(|name| self.environment.get(std::ffi::OsStr::new(name)));
        let outside: Vec<_> = launch
            .outside
            .iter()
            .filter_map(|(folder, name)| {
                let folder = real(folder)?;
                folder.parent()?;
                Some((folder, name.clone()))
            })
            .collect();
        self.state()
            .outside
            .extend(outside.iter().map(|(folder, _)| folder.clone()));
        Surroundings {
            tree: tree.to_owned(),
            outside,
            home: home.and_then(|home| real(Path::new(home))),
            readable: launch
                .readable
                .iter()
                .chain(&launch.writable)
                .filter_map(|folder| real(folder))
                .collect(),
            shared: launch.shared.iter().cloned().collect(),
            notes: launch.notes.clone(),
        }
    }

    fn start(
        &self,
        own: &Own,
        shelter: &Shelter<'_>,
        launch: Launch,
        around: &Surroundings,
    ) -> Result<Arc<Client>, Trouble> {
        let name = program_name(&launch.program);
        let command = shelter
            .command(Confined {
                program: launch.program,
                arguments: launch.arguments,
                // Not the tree: a program may obey a file in the folder it is
                // started in.
                folder: shelter.scratch.to_owned(),
                environment: launch.environment,
                readable: launch.readable,
                writable: launch.writable,
            })
            .map_err(Trouble::Over)?;
        let client = Arc::new(Client::start(Start {
            name,
            command,
            tree: shelter.tree,
            initialization: launch.initialization,
            settings: launch.settings,
            readiness: launch.readiness,
            patience: self.times.patience,
            halt: own.halt.clone(),
        })?);
        for path in launch.open.iter().take(MOST_OPEN) {
            // One that is not there is no reason to answer nothing.
            open(&client, around, path).ok();
        }
        if let Some(session) = self.state().own(own) {
            session.client = Some(Arc::clone(&client));
        }
        Ok(client)
    }

    /// Room for one more server, for which the one that was asked longest ago
    /// ends. One whose answer somebody waits for does not: two that wait would
    /// end each other for ever. `None` when this one is not wanted any more.
    fn wait_for_room(&self, own: &Own) -> Option<Permit<'_>> {
        let mut state = self.state();
        loop {
            let is_wanted = |session: &Session| session.asked.elapsed() < self.times.abandoned;
            let running = state.servers;
            let session = state.own(own)?;
            if !is_wanted(session) {
                state.sessions.remove(&own.key);
                return None;
            }
            if running < MOST_SERVERS {
                session.has_server = true;
                session.stage = Stage::WritingFiles;
                state.servers += 1;
                return Some(Permit(self));
            }
            session.stage = Stage::Starting;
            let is_one_ending =
                state.sessions.values().filter(|it| it.has_server).count() < running;
            let oldest = state
                .sessions
                .iter()
                .filter(|(_, it)| it.has_server && !(it.is_waited_for() && is_wanted(it)))
                .min_by_key(|(_, it)| it.asked)
                .map(|(key, _)| key.clone());
            if !is_one_ending && let Some(key) = oldest {
                state.stop(|it| *it == key);
                self.changed.notify_all();
            }
            state = self.wait(state, Duration::from_millis(100));
        }
    }

    fn answer_all(
        self: &Arc<Self>,
        own: &Own,
        client: &Arc<Client>,
        around: &Arc<Surroundings>,
        askers: &mut Vec<JoinHandle<()>>,
    ) -> Result<(), Failure> {
        let mut state = self.state();
        loop {
            let Some(session) = state.own(own) else {
                return Ok(());
            };
            if let Some(why) = session.over.take() {
                return Err(Failure::Other(why));
            }
            if !session.waiting.is_empty() && session.asking.len() < MOST_AT_ONCE {
                let question = session.waiting.remove(0);
                session.asking.insert(question.clone());
                let (sessions, client, around) =
                    (Arc::clone(self), Arc::clone(client), Arc::clone(around));
                let (key, number) = (own.key.clone(), own.number);
                let asker = std::thread::Builder::new()
                    .name("language-question".to_owned())
                    .spawn(move || sessions.answer(&key, number, &client, &around, &question))
                    .map_err(|error| Failure::Other(format!("It could not be asked: {error}.")))?;
                askers.retain(|asker| !asker.is_finished());
                askers.push(asker);
                continue;
            }
            let mut time = Duration::from_secs(1);
            if !session.is_busy() {
                let left = self.times.idle.saturating_sub(session.asked.elapsed());
                // One that ended by itself is started again when it is needed.
                if left.is_zero() || client.is_closed() {
                    state.sessions.remove(&own.key);
                    return Ok(());
                }
                time = time.min(left);
            }
            state = self.wait(state, time);
        }
    }

    fn answer(
        &self,
        key: &Key,
        number: u64,
        client: &Client,
        around: &Surroundings,
        question: &Question,
    ) {
        // Whoever asked would otherwise wait for ever.
        let answered = catch_unwind(AssertUnwindSafe(|| answer(client, around, question)))
            .unwrap_or_else(|_| Err(Trouble::Refused(BROKEN.to_owned())));
        let mut state = self.state();
        if let Some(session) = state.numbered(key, number) {
            match answered {
                Ok(answer) => {
                    session.asking.remove(question);
                    if session.answers.len() >= MOST_ANSWERS {
                        session.answers.clear();
                        session.uncollected.clear();
                    }
                    session.uncollected.insert(question.clone());
                    session.answers.insert(question.clone(), answer);
                }
                Err(Trouble::Refused(why)) => {
                    session.asking.remove(question);
                    state.fail(key, vec![question.clone()], &Failure::Other(why));
                }
                // The question is failed with the session.
                Err(Trouble::Over(why)) => session.over = Some(why),
                Err(Trouble::Halted) => {}
            }
        }
        drop(state);
        self.changed.notify_all();
    }

    pub(crate) fn stop(&self, repository: &str) {
        self.state().stop(|key| key.tree.repository == repository);
        self.changed.notify_all();
    }

    /// Ends all, and waits a moment for them to be gone.
    pub(crate) fn close(&self) {
        let mut state = self.state();
        self.closing.set();
        state.stop(|_| true);
        self.changed.notify_all();
        let deadline = Instant::now() + Duration::from_secs(3);
        while state.threads > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self.wait(state, left);
        }
    }

    pub(crate) fn read_outside(&self, source: &Source) -> Result<String, String> {
        let Source::Outside { label, path } = source else {
            return Err("This file is part of the revision.".to_owned());
        };
        let refused = || format!("{label} is not in a folder that a language server reads.");
        let file = plain(std::fs::canonicalize(path).map_err(|_| refused())?);
        let is_known = self
            .state()
            .outside
            .iter()
            .any(|folder| file.starts_with(folder));
        if !is_known {
            return Err(refused());
        }
        let bytes = read_bytes(&file, MAX_SOURCE_BYTES as u64).ok_or_else(|| {
            format!(
                "{label} can't be shown: it is not a file, or is larger than {} KB.",
                MAX_SOURCE_BYTES / 1024
            )
        })?;
        String::from_utf8(bytes)
            .map_err(|_| format!("{label} can't be shown: it is not text in UTF-8."))
    }
}

impl State {
    fn own(&mut self, own: &Own) -> Option<&mut Session> {
        self.numbered(&own.key, own.number)
    }

    fn numbered(&mut self, key: &Key, number: u64) -> Option<&mut Session> {
        self.sessions
            .get_mut(key)
            .filter(|session| session.number == number)
    }

    fn stop(&mut self, which: impl Fn(&Key) -> bool) {
        self.sessions.retain(|key, session| {
            let stops = which(key);
            if stops {
                session.halt.set();
            }
            !stops
        });
        self.failures.retain(|(key, _), _| !which(key));
    }

    fn fail(&mut self, key: &Key, questions: Vec<Question>, failure: &Failure) {
        // Those nobody came back for.
        if self.failures.len() >= MOST_ANSWERS {
            self.failures.clear();
        }
        for question in questions {
            self.failures
                .insert((key.clone(), question), (Instant::now(), failure.clone()));
        }
    }
}

impl Copy {
    fn write(&self, write: Write) -> Result<(), String> {
        let _alone = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if self.is_written.load(Ordering::Relaxed) {
            return Ok(());
        }
        // What an earlier try left.
        if self.tree.exists() {
            std::fs::remove_dir_all(&self.tree)
                .map_err(|error| format!("{}: {error}.", self.tree.display()))?;
        }
        create_private(&self.tree).map_err(|error| format!("{}: {error}.", self.tree.display()))?;
        write(&self.tree)?;
        self.is_written.store(true, Ordering::Relaxed);
        Ok(())
    }
}

/// What every program that is started for a server is given.
struct Shelter<'a> {
    sandbox: Option<&'a Sandbox>,
    environment: &'a Environment,
    tree: &'a Path,
    scratch: &'a Path,
    kept: &'a Path,
}

impl Shelter<'_> {
    fn command(&self, mut confined: Confined) -> Result<std::process::Command, String> {
        confined.environment = environment_for(self.environment, &confined.environment);
        confined.readable.push(self.tree.to_owned());
        confined
            .writable
            .extend([self.scratch.to_owned(), self.kept.to_owned()]);
        command(self.sandbox, &confined)
    }

    fn run(
        &self,
        tool: Tool,
        limit: Duration,
        halt: &Halt,
    ) -> Result<std::process::Output, String> {
        let name = program_name(&tool.program);
        let mut command = self.command(Confined {
            program: tool.program,
            arguments: tool.arguments,
            folder: tool.folder,
            environment: tool.environment,
            readable: tool.readable,
            writable: tool.writable,
        })?;
        run_to_end(&name, &mut command, limit, halt)
    }
}

const BROKEN: &str = "The answer could not be put together.";

fn broken() -> Failure {
    Failure::Other(BROKEN.to_owned())
}

fn program_name(program: &Path) -> String {
    program.file_stem().map_or_else(
        || program.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}
