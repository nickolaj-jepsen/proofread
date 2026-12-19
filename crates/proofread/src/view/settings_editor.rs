//! Which editor files are opened in.

use gpui_kit::SharedString;
use gpui_kit::component::setting::SettingItem;
use proofread_editor::Command;
use proofread_preferences::{EDITOR, EDITOR_COMMAND, EditorChoice};

use super::settings_declared::Field;
use super::settings_pages::{About, SettingsPages};
use super::*;
use crate::OpenInEditor;
use crate::editor::{Chosen, environment, known, path, title};

pub(super) const EDITOR_ROW: &str = "editor";
pub(super) const EDITOR_COMMAND_ROW: &str = "editor-command";

#[derive(Default)]
pub(super) struct Editors {
    /// Those that are there, once they were looked for.
    found: Vec<EditorChoice>,
    /// What stands in the way of the chosen one.
    problem: Option<String>,
    /// What was chosen when they were looked for.
    sought: Option<(Option<EditorChoice>, Option<String>)>,
    look: Option<Task<()>>,
}

pub(super) fn editor_words(choice: Option<EditorChoice>) -> &'static str {
    choice.map_or("None", title)
}

impl SettingsPages {
    pub(super) fn takes_a_command(&self, cx: &App) -> bool {
        self.preferences.read(cx).get(&EDITOR) == Some(EditorChoice::Command)
    }

    /// Looks again when another editor or command counts.
    pub(super) fn follow_editor(&mut self, cx: &mut Context<Self>) {
        let preferences = self.preferences.read(cx);
        let now = (preferences.get(&EDITOR), preferences.get(&EDITOR_COMMAND));
        if self.editors.sought.as_ref() != Some(&now) {
            self.look_for_editors(cx);
        }
    }

    /// Off the interface's thread: a directory of the `PATH` can be slow to
    /// answer.
    pub(super) fn look_for_editors(&mut self, cx: &mut Context<Self>) {
        let preferences = self.preferences.read(cx);
        let sought = (preferences.get(&EDITOR), preferences.get(&EDITOR_COMMAND));
        if self.editors.sought.as_ref() != Some(&sought) {
            self.editors.problem = None;
        }
        self.editors.sought = Some(sought);
        let chosen = Chosen::of(preferences);
        let environment = environment(cx);
        self.editors.look = Some(cx.spawn(async move |this, cx| {
            let read = cx.background_spawn(async move {
                let path = path(&environment);
                let is_there = |choice: &EditorChoice| {
                    known(*choice).is_some_and(|editor| editor.find(path).is_some())
                };
                let found = EditorChoice::ALL.into_iter().filter(is_there).collect();
                (found, chosen.and_then(|chosen| chosen.problem(path)))
            });
            let (found, problem): (Vec<EditorChoice>, _) = read.await;
            this.update(cx, |this, cx| {
                if this.editors.found != found || this.editors.problem != problem {
                    this.editors.found = found;
                    this.editors.problem = problem;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(super) fn editor_rows(&self, cx: &App) -> Vec<SettingItem> {
        let chosen = self.preferences.read(cx).get(&EDITOR);
        let takes_a_command = chosen == Some(EditorChoice::Command);
        let offered = EditorChoice::ALL.into_iter().filter(|choice| {
            *choice == EditorChoice::Command
                || Some(*choice) == chosen
                || self.editors.found.contains(choice)
        });
        let options = offered.map(|choice| {
            let label: SharedString = title(choice).into();
            (label, Some(choice), Some(choice) == chosen)
        });
        let shown = chosen.map_or("Choose an editor", title);
        let key = proofread_keys::key_text(&OpenInEditor, cx).unwrap_or_default();
        let problem = self.editors.problem.clone();
        let mut rows = vec![self.row(
            EDITOR_ROW,
            &EDITOR,
            About {
                help: format!("{key} opens the file you are reading, at the selected line."),
                problem: problem.clone().filter(|_| !takes_a_command),
            },
            |choice| editor_words(*choice).to_owned(),
            self.choice(EDITOR_ROW, &EDITOR, shown.into(), options.collect()),
            cx,
        )];
        if takes_a_command {
            rows.push(self.command_row(problem, cx));
        }
        rows
    }

    fn command_row(&self, problem: Option<String>, cx: &App) -> SettingItem {
        let is_set = self.preferences.read(cx).get(&EDITOR_COMMAND).is_some();
        let help = "For example: foot vim +{line} {file}. No shell reads it.";
        let mut about = self.about_typed(&Field::EditorCommand, help.to_owned());
        // Before anything is typed the empty field says enough.
        about.problem = about.problem.or(problem.filter(|_| is_set));
        let field = self.typed_field(
            &Field::EditorCommand,
            &EDITOR_COMMAND_ROW.into(),
            super::settings_declared::TEXT_WIDTH,
        );
        self.row(
            EDITOR_COMMAND_ROW,
            &EDITOR_COMMAND,
            about,
            |command| command.clone().unwrap_or_else(|| "No command".to_owned()),
            move |_, _, cx| div().children(field(cx)).into_any_element(),
            cx,
        )
    }
}

/// Why this cannot be the command, for its field.
pub(super) fn refusal(command: &str) -> Option<String> {
    Command::parse(command).err().map(|why| why.to_string())
}
