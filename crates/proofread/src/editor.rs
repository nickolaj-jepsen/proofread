//! The editor the reviewer chose, and the session it is started in. Both come
//! from the reviewer alone: no repository, review or plugin has a say in them.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::App;
use proofread_editor::{Command, Editor, Start, editor, session_environment};
use proofread_preferences::{EDITOR, EDITOR_COMMAND, EditorChoice};

use crate::AppPreferences;

pub(crate) type Environment = Arc<BTreeMap<OsString, OsString>>;

struct Session(Environment);

impl gpui_kit::Global for Session {}

/// In place of the environment Proofread was started with.
pub fn set_environment(environment: BTreeMap<OsString, OsString>, cx: &mut App) {
    cx.set_global(Session(Arc::new(session_environment(environment))));
}

pub(crate) fn environment(cx: &App) -> Environment {
    match cx.try_global::<Session>() {
        Some(session) => session.0.clone(),
        None => {
            let folders: &[&str] = if cfg!(target_os = "macos") {
                &MACOS_PROGRAM_FOLDERS
            } else {
                &[]
            };
            let session = session_environment(std::env::vars_os());
            Arc::new(with_program_folders(session, folders))
        }
    }
}

/// A program that macOS starts from the Finder or the Dock gets a short `PATH`,
/// without the folders that editors put their commands in.
const MACOS_PROGRAM_FOLDERS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// Adds the folders that `PATH` lacks, after those it has.
fn with_program_folders(
    mut environment: BTreeMap<OsString, OsString>,
    folders: &[&str],
) -> BTreeMap<OsString, OsString> {
    if folders.is_empty() {
        return environment;
    }
    let current = environment.get(OsStr::new("PATH")).cloned();
    // An empty entry is the folder Proofread was started in: it is not kept.
    let mut all: Vec<PathBuf> = std::env::split_paths(&current.unwrap_or_default())
        .filter(|known| !known.as_os_str().is_empty())
        .collect();
    for folder in folders {
        if !all.iter().any(|known| known == Path::new(folder)) {
            all.push(PathBuf::from(folder));
        }
    }
    if let Ok(joined) = std::env::join_paths(all) {
        environment.insert("PATH".into(), joined);
    }
    environment
}

pub(crate) fn path(environment: &Environment) -> Option<&OsStr> {
    proofread_editor::variable(environment, "PATH")
}

/// `None` is the command that the reviewer wrote.
pub(crate) fn known(choice: EditorChoice) -> Option<&'static Editor> {
    editor(choice.token())
}

pub(crate) fn title(choice: EditorChoice) -> &'static str {
    known(choice).map_or("Custom command", |editor| editor.title)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Chosen {
    Known(&'static Editor),
    /// As it was written, if it was.
    Command(Option<String>),
}

impl Chosen {
    pub(crate) fn of(preferences: &AppPreferences) -> Option<Self> {
        let choice = preferences.get(&EDITOR)?;
        Some(match known(choice) {
            Some(editor) => Self::Known(editor),
            None => Self::Command(preferences.get(&EDITOR_COMMAND)),
        })
    }

    /// What stands in the way of starting it. This reads the disk.
    pub(crate) fn problem(&self, path: Option<&OsStr>) -> Option<String> {
        self.start(path, Path::new("/"), None).err()
    }

    /// The editor's name, when it would not show this file but do what it says.
    pub(crate) fn obeys(&self, file: &Path) -> Option<String> {
        match self {
            Self::Known(editor) => editor.obeys(file).then(|| editor.title.to_owned()),
            Self::Command(text) => {
                let command = Command::parse(text.as_deref()?).ok()?;
                command.obeys(file).then(|| command.program().to_owned())
            }
        }
    }

    pub(crate) fn start(
        &self,
        path: Option<&OsStr>,
        file: &Path,
        line: Option<usize>,
    ) -> Result<Start, String> {
        let there = |found: Option<PathBuf>, name: &str| {
            found.ok_or_else(|| match Path::new(name).is_absolute() {
                true => format!("There is no program {name}."),
                false => format!("{name} was not found on your PATH."),
            })
        };
        match self {
            Self::Known(editor) => {
                let program = there(editor.find(path), editor.title)?;
                Ok(editor.start(program, file, line))
            }
            Self::Command(None) => Err("No command is set.".to_owned()),
            Self::Command(Some(text)) => {
                let command = Command::parse(text)
                    .map_err(|why| format!("The command does not count. {why}"))?;
                let program = there(command.find(path), command.program())?;
                Ok(command.start(program, file, line))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_is_a_known_editor_or_the_command() {
        let ids = EditorChoice::ALL.map(|choice| known(choice).map(|editor| editor.id));
        let known: Vec<&str> = ids.into_iter().flatten().collect();
        let all: Vec<&str> = proofread_editor::EDITORS.iter().map(|it| it.id).collect();
        assert_eq!(known, all);
        assert_eq!(title(EditorChoice::Command), "Custom command");
    }

    #[test]
    fn folders_the_path_lacks_are_added_after_its_own() {
        let path = |environment: &BTreeMap<OsString, OsString>| {
            let value = environment.get(OsStr::new("PATH")).cloned();
            std::env::split_paths(&value.unwrap_or_default()).collect::<Vec<_>>()
        };
        let folders = ["/opt/homebrew/bin", "/usr/local/bin"];
        let started: BTreeMap<OsString, OsString> =
            [("PATH".into(), "/usr/bin:/usr/local/bin".into())].into();
        if cfg!(unix) {
            let added = with_program_folders(started.clone(), &folders);
            let expected = ["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"];
            assert_eq!(path(&added), expected.map(PathBuf::from));
        }
        assert_eq!(with_program_folders(started.clone(), &[]), started);
        let none = with_program_folders(BTreeMap::new(), &folders[..1]);
        assert_eq!(path(&none), [PathBuf::from("/opt/homebrew/bin")]);
    }
}
