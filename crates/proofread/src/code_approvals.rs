//! That the reviewer lets language servers read the code of a repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use proofread_atomic_file::{DOCUMENT_MAX_BYTES, read_text, replace_privately};
use serde_json::{Map, Value, json};

const FILE: &str = "code-approvals.json";
const LOCK: &str = "code-approvals.lock";
const VERSION: u64 = 1;
const REPOSITORIES: &str = "repositories";

const MAX_REPOSITORIES: usize = 500;

/// A save takes a moment, and a window that closes waits for it.
const LOCK_PATIENCE: Duration = Duration::from_secs(2);

/// In characters.
const MAX_NAME: usize = 200;

/// The names of the repositories by their identities. `None` is an entry that
/// cannot be read, or in a change one that is taken back. Neither allows
/// anything.
type Approvals = BTreeMap<String, Option<String>>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ApprovalsFile(PathBuf);

impl ApprovalsFile {
    fn in_data_home(data_home: &Path) -> Self {
        Self(data_home.join(FILE))
    }

    fn read(&self) -> Result<Approvals, String> {
        Ok(known(&self.document()?))
    }

    /// Keeps other processes from saving what they read before this save. `None`
    /// where files cannot be locked, or one does not let go.
    fn lock(&self) -> Option<File> {
        std::fs::create_dir_all(self.0.parent()?).ok()?;
        let mut options = File::options();
        options.write(true).create(true).truncate(false);
        let lock = options.open(self.0.with_file_name(LOCK)).ok()?;
        let until = Instant::now() + LOCK_PATIENCE;
        loop {
            match lock.try_lock() {
                Ok(()) => return Some(lock),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return None,
            }
        }
    }

    /// Returns what the file then allows. Read again first: another window or
    /// process may have saved since.
    fn save(&self, changes: &Approvals) -> Result<Approvals, String> {
        let _lock = self.lock();
        let before = self.document()?;
        let mut after = before.clone();
        after.insert("version".to_owned(), VERSION.into());
        let repositories = after
            .entry(REPOSITORIES)
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(repositories) = repositories.as_object_mut() else {
            return Err(format!("{FILE} cannot be read"));
        };
        for (repository, name) in changes {
            match name {
                Some(name) => {
                    let entry = repositories
                        .entry(repository.clone())
                        .or_insert(Value::Null);
                    if !entry.is_object() {
                        *entry = Value::Object(Map::new());
                    }
                    entry["name"] = json!(name);
                }
                None => {
                    repositories.remove(repository);
                }
            }
        }
        let is_growing = changes.values().any(Option::is_some);
        if is_growing && repositories.len() > MAX_REPOSITORIES {
            return Err(format!(
                "{FILE} holds at most {MAX_REPOSITORIES} repositories, so stop allowing one first"
            ));
        }
        let nothing_to_take_back = before.is_empty() && repositories.is_empty();
        if after != before && !nothing_to_take_back {
            serde_json::to_string_pretty(&after)
                .map_err(std::io::Error::other)
                .and_then(|text| {
                    // It could not be read again.
                    if text.len() >= DOCUMENT_MAX_BYTES {
                        return Err(std::io::Error::other("it would be too large"));
                    }
                    replace_privately(&self.0, format!("{text}\n").as_bytes())
                })
                .map_err(|error| format!("{FILE} could not be saved: {error}"))?;
        }
        Ok(known(&after))
    }

    fn document(&self) -> Result<Map<String, Value>, String> {
        let text = match read_text(&self.0, DOCUMENT_MAX_BYTES) {
            Ok(Some(text)) => text,
            Ok(None) => return Ok(Map::new()),
            Err(error) => return Err(format!("{FILE} cannot be read: {error}")),
        };
        let document = match serde_json::from_str(&text) {
            Ok(Value::Object(document)) => document,
            Ok(_) => return Err(format!("{FILE} is not a JSON object")),
            Err(error) => return Err(format!("{FILE} is not valid JSON: {error}")),
        };
        if document.get(REPOSITORIES).is_some_and(|it| !it.is_object()) {
            return Err(format!(
                "{FILE} has something else in place of its repositories"
            ));
        }
        match document.get("version").and_then(Value::as_u64) {
            Some(VERSION) => Ok(document),
            _ => Err(format!(
                "{FILE} is not of version {VERSION}, the one this build reads"
            )),
        }
    }
}

fn known(document: &Map<String, Value>) -> Approvals {
    document
        .get(REPOSITORIES)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(repository, entry)| {
            let name = entry.get("name").and_then(Value::as_str);
            (repository.clone(), name.map(shown_name))
        })
        .collect()
}

fn shown_name(name: &str) -> String {
    name.chars().take(MAX_NAME).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CodeApprovalsEvent {
    /// The repository with this identity is no longer allowed: its servers are
    /// to be stopped. Also when another process took it back.
    Withdrawn(String),
}

pub(crate) struct CodeApprovals {
    file: Option<ApprovalsFile>,
    given: Approvals,
    unsaved: Approvals,
    saving: Approvals,
    /// Changes that stand only until Proofread closes.
    unkept: Approvals,
    problem: Option<String>,
    is_stale: bool,
    /// The one reader and writer, so that no older state lands on a newer.
    work: Option<Task<()>>,
}

impl EventEmitter<CodeApprovalsEvent> for CodeApprovals {}

struct Shared(Entity<CodeApprovals>);

impl Global for Shared {}

/// Reads what is allowed from this data directory, for every window. A window
/// calls it before it asks [`of`].
pub(crate) fn open(data_home: Option<&Path>, cx: &mut App) -> Entity<CodeApprovals> {
    let file = data_home.map(ApprovalsFile::in_data_home);
    if let Some(shared) = cx.try_global::<Shared>().map(|shared| shared.0.clone())
        && shared.read(cx).file == file
    {
        shared.update(cx, CodeApprovals::reload);
        return shared;
    }
    let shared = cx.new(|_| CodeApprovals::read(file));
    cx.set_global(Shared(shared.clone()));
    shared
}

/// Those that all windows share. Without [`open`] nothing is allowed at first,
/// and nothing is kept.
pub(crate) fn of(cx: &mut App) -> Entity<CodeApprovals> {
    match cx.try_global::<Shared>() {
        Some(shared) => shared.0.clone(),
        None => open(None, cx),
    }
}

impl CodeApprovals {
    fn read(file: Option<ApprovalsFile>) -> Self {
        let read = file.as_ref().map(ApprovalsFile::read);
        let (given, problem) = match read.unwrap_or_else(|| Ok(Approvals::new())) {
            Ok(given) => (given, None),
            Err(problem) => (Approvals::new(), Some(problem)),
        };
        Self {
            file,
            given,
            unsaved: Approvals::new(),
            saving: Approvals::new(),
            unkept: Approvals::new(),
            problem: problem.map(|why| until_closed(&why)),
            is_stale: false,
            work: None,
        }
    }

    pub(crate) fn is_allowed(&self, repository: &str) -> bool {
        self.name_of(repository).is_some()
    }

    fn name_of(&self, repository: &str) -> Option<&str> {
        [&self.unsaved, &self.saving, &self.unkept, &self.given]
            .into_iter()
            .find_map(|approvals| approvals.get(repository))?
            .as_deref()
    }

    /// `repository` tells it from every other, and `name` is what it is called
    /// in the settings.
    pub(crate) fn allow(&mut self, repository: &str, name: &str, cx: &mut Context<Self>) {
        if !self.is_allowed(repository) {
            self.change(repository, Some(shown_name(name)), cx);
        }
    }

    pub(crate) fn withdraw(&mut self, repository: &str, cx: &mut Context<Self>) {
        if self.is_allowed(repository) {
            self.change(repository, None, cx);
            cx.emit(CodeApprovalsEvent::Withdrawn(repository.to_owned()));
        }
    }

    fn change(&mut self, repository: &str, to: Option<String>, cx: &mut Context<Self>) {
        self.unkept.remove(repository);
        self.unsaved.insert(repository.to_owned(), to);
        cx.notify();
        self.start_work(cx);
    }

    /// Each repository that is allowed with its name, in the order of the names.
    pub(crate) fn all(&self) -> Vec<(&str, &str)> {
        let known: BTreeSet<&str> = [&self.unsaved, &self.saving, &self.unkept, &self.given]
            .into_iter()
            .flat_map(|approvals| approvals.keys().map(String::as_str))
            .collect();
        let mut all: Vec<(&str, &str)> = known
            .into_iter()
            .filter_map(|repository| Some((repository, self.name_of(repository)?)))
            .collect();
        all.sort_by_key(|(repository, name)| (name.to_lowercase(), *repository));
        all
    }

    /// Why the file counts for nothing, or a change to it was not saved, in
    /// whole sentences.
    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// A window that closes waits for it.
    pub(crate) fn is_saving(&self) -> bool {
        !self.unsaved.is_empty() || !self.saving.is_empty()
    }

    /// Takes up what another process saved.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.is_stale = self.file.is_some();
        self.start_work(cx);
    }

    fn start_work(&mut self, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let file = self.file.clone();
        if !self.unsaved.is_empty() {
            let mut changes = std::mem::take(&mut self.unkept);
            changes.append(&mut self.unsaved);
            self.saving = changes.clone();
            self.work = Some(cx.spawn(async move |this, cx| {
                let saved = cx.background_spawn(async move {
                    match file {
                        Some(file) => file.save(&changes),
                        None => Err("There is no folder to keep this in".to_owned()),
                    }
                });
                let saved = saved.await;
                this.update(cx, |this, cx| this.finish_save(saved, cx)).ok();
            }));
        } else if std::mem::take(&mut self.is_stale)
            && let Some(file) = file
        {
            self.work = Some(cx.spawn(async move |this, cx| {
                let read = cx.background_spawn(async move { file.read() }).await;
                this.update(cx, |this, cx| this.finish_read(read, cx)).ok();
            }));
        }
    }

    fn finish_save(&mut self, saved: Result<Approvals, String>, cx: &mut Context<Self>) {
        match saved {
            Ok(given) => self.take_up(given, None, cx),
            Err(why) => {
                self.unkept = std::mem::take(&mut self.saving);
                self.problem = Some(until_closed(&why));
            }
        }
        // Also when nothing else is different: a closing window waits for it.
        cx.notify();
        self.finish_work(cx);
    }

    fn finish_read(&mut self, read: Result<Approvals, String>, cx: &mut Context<Self>) {
        match read {
            // What was not saved is still said.
            Ok(given) if !self.unkept.is_empty() => self.take_up(given, self.problem.clone(), cx),
            Ok(given) => self.take_up(given, None, cx),
            Err(why) => self.take_up(Approvals::new(), Some(until_closed(&why)), cx),
        }
        self.finish_work(cx);
    }

    fn finish_work(&mut self, cx: &mut Context<Self>) {
        self.work = None;
        self.start_work(cx);
    }

    fn take_up(&mut self, given: Approvals, problem: Option<String>, cx: &mut Context<Self>) {
        let before: Vec<String> = self.all().iter().map(|(it, _)| (*it).to_owned()).collect();
        let is_new = self.given != given || self.problem != problem;
        self.given = given;
        self.problem = problem;
        self.saving.clear();
        for repository in before {
            if !self.is_allowed(&repository) {
                cx.emit(CodeApprovalsEvent::Withdrawn(repository));
            }
        }
        if is_new {
            cx.notify();
        }
    }
}

fn until_closed(why: &str) -> String {
    format!("{why}. What you change here lasts until you close Proofread.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;
    use tempfile::TempDir;

    const ONE: &str = "/home/me/one";
    const TWO: &str = "https://github.com/octo/two";

    fn change(repository: &str, name: Option<&str>) -> Approvals {
        Approvals::from([(repository.to_owned(), name.map(str::to_owned))])
    }

    fn file(place: &TempDir) -> ApprovalsFile {
        ApprovalsFile::in_data_home(place.path())
    }

    fn place() -> TempDir {
        TempDir::new().expect("a temporary directory")
    }

    fn write(place: &TempDir, text: &str) {
        std::fs::write(place.path().join(FILE), text).expect("written");
    }

    fn text(place: &TempDir) -> String {
        std::fs::read_to_string(place.path().join(FILE)).expect("the file")
    }

    #[test]
    fn an_approval_is_read_back_as_it_was_given_and_taken_back() {
        let place = place();
        assert_eq!(file(&place).read(), Ok(Approvals::new()));
        let one = change(ONE, Some("one"));
        assert_eq!(file(&place).save(&one), Ok(one.clone()));
        assert_eq!(file(&place).read(), Ok(one));
        assert_eq!(file(&place).save(&change(ONE, None)), Ok(Approvals::new()));
        assert_eq!(file(&place).read(), Ok(Approvals::new()));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_current_user_may_read_the_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let place = place();
        file(&place).save(&change(ONE, Some("one"))).expect("saved");
        let found = std::fs::metadata(place.path().join(FILE)).expect("the file");
        assert_eq!(found.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn what_another_window_saved_and_what_is_not_known_stay() {
        let place = place();
        let theirs = json!({
            "version": 1,
            "later": true,
            "repositories": {
                (ONE): {"name": "one", "note": "theirs"},
                "/bad": {"name": 3},
                "/worse": 3,
            }
        });
        write(&place, &theirs.to_string());
        let read = file(&place).read().expect("read");
        assert_eq!(read[ONE].as_deref(), Some("one"));
        assert_eq!((&read["/bad"], &read["/worse"]), (&None, &None));
        file(&place).save(&change(TWO, Some("two"))).expect("saved");
        file(&place).save(&change(ONE, Some("uno"))).expect("saved");
        let now: Value = serde_json::from_str(&text(&place)).expect("JSON");
        assert_eq!(now["later"], json!(true));
        assert_eq!(
            now["repositories"][ONE],
            json!({"name": "uno", "note": "theirs"})
        );
        assert_eq!(now["repositories"]["/bad"], theirs["repositories"]["/bad"]);
        assert_eq!(now["repositories"][TWO]["name"], json!("two"));
    }

    #[test]
    fn a_save_waits_for_that_of_another_process() {
        let place = place();
        file(&place).save(&change(ONE, Some("one"))).expect("saved");
        let lock = file(&place).lock().expect("the lock");
        let ours = file(&place);
        let saving = std::thread::spawn(move || ours.save(&change(TWO, Some("two"))));
        std::thread::sleep(Duration::from_millis(100));
        write(&place, r#"{"version": 1, "repositories": {}}"#);
        drop(lock);
        let saved = saving.join().expect("no panic").expect("saved");
        assert_eq!(saved, change(TWO, Some("two")));
        assert_eq!(file(&place).read(), Ok(saved));
    }

    #[test]
    fn a_file_that_cannot_be_read_allows_nothing_and_is_never_overwritten() {
        let place = place();
        for broken in [
            "{",
            "[]",
            r#"{"repositories": {}}"#,
            r#"{"version": 2, "repositories": {}}"#,
            r#"{"version": 1, "repositories": 3}"#,
        ] {
            write(&place, broken);
            assert!(file(&place).read().is_err(), "{broken}");
            let saved = file(&place).save(&change(ONE, Some("one")));
            assert!(saved.is_err_and(|why| why.contains(FILE)), "{broken}");
            assert_eq!(text(&place), broken);
        }
    }

    #[test]
    fn taking_back_what_was_never_given_makes_no_file() {
        let place = place();
        file(&place)
            .save(&change(ONE, None))
            .expect("nothing to do");
        assert!(!place.path().join(FILE).exists());
    }

    #[test]
    fn the_file_holds_no_more_than_it_can_be_read_with() {
        let place = place();
        let many: Approvals = (0..MAX_REPOSITORIES)
            .map(|at| (format!("/{at}"), Some(at.to_string())))
            .collect();
        file(&place).save(&many).expect("as many as fit");
        let before = text(&place);
        let one_more = file(&place).save(&change(ONE, Some("one")));
        assert!(one_more.is_err_and(|why| why.contains("at most 500")));
        assert_eq!(text(&place), before);
        file(&place).save(&change("/0", None)).expect("one goes");
        file(&place).save(&change(ONE, Some("one"))).expect("saved");

        let huge = "x".repeat(DOCUMENT_MAX_BYTES);
        let before = text(&place);
        file(&place).save(&change("/1", None)).expect("one goes");
        let saved = file(&place).save(&change(&huge, Some("huge")));
        assert!(saved.is_err_and(|why| why.contains("too large")));
        assert!(text(&place).len() < before.len());
    }

    fn all(approvals: &Entity<CodeApprovals>, cx: &TestAppContext) -> Vec<(String, String)> {
        approvals.read_with(cx, |approvals, _| {
            let all = approvals.all().into_iter();
            all.map(|(it, name)| (it.to_owned(), name.to_owned()))
                .collect()
        })
    }

    fn pair(repository: &str, name: &str) -> (String, String) {
        (repository.to_owned(), name.to_owned())
    }

    fn withdrawn(
        approvals: &Entity<CodeApprovals>,
        cx: &mut TestAppContext,
    ) -> Rc<RefCell<Vec<String>>> {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let hear = heard.clone();
        cx.update(|cx| {
            cx.subscribe(approvals, move |_, event, _| {
                let CodeApprovalsEvent::Withdrawn(repository) = event;
                hear.borrow_mut().push(repository.clone());
            })
            .detach();
        });
        heard
    }

    #[gpui_kit::test]
    fn an_approval_counts_at_once_and_outlasts_proofread(cx: &mut TestAppContext) {
        let place = place();
        let approvals = cx.update(|cx| open(Some(place.path()), cx));
        assert_eq!(cx.update(of), approvals, "every window has the same");
        let heard = withdrawn(&approvals, cx);
        approvals.update(cx, |it, cx| {
            it.allow(TWO, "two", cx);
            it.allow(ONE, "One", cx);
            assert!(it.is_allowed(ONE) && it.is_saving());
        });
        cx.run_until_parked();
        assert!(!approvals.read_with(cx, |it, _| it.is_saving()));
        let both = vec![pair(ONE, "One"), pair(TWO, "two")];
        assert_eq!(all(&approvals, cx), both);
        let later = CodeApprovals::read(Some(file(&place)));
        assert_eq!(later.all(), [(ONE, "One"), (TWO, "two")]);

        approvals.update(cx, |it, cx| {
            it.withdraw(ONE, cx);
            it.withdraw("/never/allowed", cx);
            assert!(!it.is_allowed(ONE));
        });
        cx.run_until_parked();
        assert_eq!(*heard.borrow(), [ONE]);
        assert!(!CodeApprovals::read(Some(file(&place))).is_allowed(ONE));
    }

    #[gpui_kit::test]
    fn the_end_of_a_save_that_changed_nothing_is_told_too(cx: &mut TestAppContext) {
        let place = place();
        let approvals = cx.update(|cx| open(Some(place.path()), cx));
        approvals.update(cx, |it, cx| {
            it.allow(ONE, "one", cx);
            it.withdraw(ONE, cx);
        });
        let last_seen = Rc::new(RefCell::new(None));
        let seen = last_seen.clone();
        cx.update(|cx| {
            cx.observe(&approvals, move |it, cx| {
                *seen.borrow_mut() = Some(it.read(cx).is_saving());
            })
            .detach();
        });
        cx.run_until_parked();
        assert_eq!(*last_seen.borrow(), Some(false));
    }

    #[gpui_kit::test]
    fn what_another_process_took_back_is_withdrawn_here_too(cx: &mut TestAppContext) {
        let place = place();
        let approvals = cx.update(|cx| open(Some(place.path()), cx));
        let heard = withdrawn(&approvals, cx);
        approvals.update(cx, |it, cx| it.allow(ONE, "one", cx));
        cx.run_until_parked();
        file(&place).save(&change(ONE, None)).expect("saved");
        file(&place).save(&change(TWO, Some("two"))).expect("saved");
        approvals.update(cx, CodeApprovals::reload);
        cx.run_until_parked();
        assert_eq!(all(&approvals, cx), [pair(TWO, "two")]);
        assert_eq!(*heard.borrow(), [ONE]);
    }

    #[gpui_kit::test]
    fn with_a_file_that_cannot_be_read_an_approval_lasts_until_proofread_closes(
        cx: &mut TestAppContext,
    ) {
        let place = place();
        write(&place, "{ not finished");
        let approvals = cx.update(|cx| open(Some(place.path()), cx));
        let problem =
            |cx: &TestAppContext| approvals.read_with(cx, |it, _| it.problem().map(str::to_owned));
        let said = problem(cx).expect("it is said at once");
        assert!(
            said.contains(FILE) && said.contains("until you close"),
            "{said}"
        );
        approvals.update(cx, |it, cx| it.allow(ONE, "one", cx));
        cx.run_until_parked();
        assert_eq!(all(&approvals, cx), [pair(ONE, "one")]);
        assert!(problem(cx).is_some());
        assert_eq!(text(&place), "{ not finished");

        // Once the file is right again the next change takes the others along.
        std::fs::remove_file(place.path().join(FILE)).expect("remove it");
        approvals.update(cx, |it, cx| it.allow(TWO, "two", cx));
        cx.run_until_parked();
        assert_eq!(problem(cx), None);
        assert!(CodeApprovals::read(Some(file(&place))).is_allowed(ONE));
    }

    #[gpui_kit::test]
    fn without_a_data_directory_an_approval_lasts_until_proofread_closes(cx: &mut TestAppContext) {
        let approvals = cx.update(of);
        approvals.update(cx, |it, cx| it.allow(ONE, "one", cx));
        cx.run_until_parked();
        assert_eq!(all(&approvals, cx), [pair(ONE, "one")]);
        assert!(approvals.read_with(cx, |it, _| it.problem().is_some()));
        approvals.update(cx, |it, cx| it.withdraw(ONE, cx));
        cx.run_until_parked();
        assert!(all(&approvals, cx).is_empty());
    }
}
