//! Which programs read the code to find its names, and in which repositories
//! they may.

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::SharedString;
use gpui_kit::component::setting::{SettingItem, SettingPage};
use proofread_editor::find_program;
use proofread_keys::key_text;
use proofread_language::Language;
use proofread_preferences::language_server;
use proofread_ui_reader::ShowDefinition;

use super::settings_declared::{Field, TEXT_WIDTH};
use super::settings_managed::named_row;
use super::settings_pages::{RowName, SettingsPages, row_id};
use super::settings_plugins::{alert, column, section, status, whole_page};
use super::*;

/// The setting the palette and the window name when they mean the page.
pub(super) const CODE_NAVIGATION: &str = "code-navigation";

/// Where it stands among the pages.
pub(super) const PAGE: usize = 2;

const TITLE: &str = "Code navigation";

const FOUND: &str = "Where a field is empty, the program is looked for on your PATH and in the \
     project's direnv environment, which is not used for pull requests. A chosen program is also \
     used on an ssh host, if it is there.";

const NONE_ALLOWED: &str = "None. You are asked when you first look up a name in a repository.";

type Programs = BTreeMap<Language, String>;

#[derive(Default)]
pub(super) struct Servers {
    /// Those of the chosen programs that cannot be run.
    problems: Programs,
    /// What was chosen when they were looked for.
    sought: Programs,
    look: Option<Task<()>>,
}

/// The row where the program of this language is chosen.
pub(super) fn language_server_row(language: Language) -> SharedString {
    format!("language-server-{}", language.token()).into()
}

pub(super) fn server_name(language: Language) -> RowName {
    RowName {
        id: language_server_row(language),
        title: language.title().into(),
    }
}

pub(super) fn path_words(path: &Option<String>) -> String {
    path.clone().unwrap_or_else(|| "Not set".to_owned())
}

/// Why this cannot be the path of a program, for its field.
pub(super) fn refusal(path: &str) -> Option<String> {
    let is_full = Path::new(path).is_absolute();
    (!is_full).then(|| "It has to be the full path of a program.".to_owned())
}

fn looked_for(language: Language) -> &'static str {
    match language {
        Language::Rust => "rust-analyzer",
        Language::TypeScript => "tsc 7, tsgo, vtsls or typescript-language-server",
        Language::Python => "ty or zuban",
        Language::Go => "gopls",
    }
}

fn repository_row(repository: &str) -> SharedString {
    format!("code-repository/{repository}").into()
}

impl SettingsPages {
    fn chosen_servers(&self, cx: &App) -> Programs {
        let preferences = self.preferences.read(cx);
        let chosen = Language::ALL.into_iter().filter_map(|language| {
            let program = preferences.get(&language_server(language.token()))?;
            Some((language, program))
        });
        chosen.collect()
    }

    /// Looks again when another program counts.
    pub(super) fn follow_servers(&mut self, cx: &mut Context<Self>) {
        if self.servers.sought != self.chosen_servers(cx) {
            self.look_for_servers(cx);
        }
    }

    /// Off the interface's thread: a program can be on a disk that is slow to
    /// answer.
    pub(super) fn look_for_servers(&mut self, cx: &mut Context<Self>) {
        let sought = self.chosen_servers(cx);
        // What was said of another program does not hold for this one.
        let before = std::mem::replace(&mut self.servers.sought, sought.clone());
        self.servers
            .problems
            .retain(|language, _| before.get(language) == sought.get(language));
        self.servers.look = Some(cx.spawn(async move |this, cx| {
            let missing = cx.background_spawn(async move {
                let missing = sought
                    .into_iter()
                    .filter(|(_, program)| find_program(program, None).is_none());
                missing
                    .map(|(language, program)| {
                        let why = format!("There is no program {program} that can be run.");
                        (language, why)
                    })
                    .collect()
            });
            let problems = missing.await;
            this.update(cx, |this, cx| {
                if this.servers.problems != problems {
                    this.servers.problems = problems;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(super) fn code_page(&self, cx: &App) -> SettingPage {
        let mut servers = vec![
            SettingItem::render(|_, _, cx| {
                status("proofread-code-servers-found", FOUND.to_owned(), cx)
            })
            .keywords([FOUND]),
        ];
        servers.extend(Language::ALL.map(|language| self.server_row(language, cx)));
        let mut items = vec![self.code_top(cx)];
        items.extend(section("Language servers", servers));
        items.extend(section(
            "Allowed repositories",
            self.allowed_repositories(cx),
        ));
        self.page(TITLE, IconName::BookOpen)
            .group(whole_page(items))
    }

    fn code_top(&self, cx: &App) -> SettingItem {
        let click = if cfg!(target_os = "macos") {
            "Cmd-click"
        } else {
            "Ctrl-click"
        };
        let key = key_text(&ShowDefinition, cx).map(|key| format!(" or press {key}"));
        let about = format!(
            "{click} a name{} to see its definition. Language servers start when you ask and stop \
             when idle.",
            key.unwrap_or_default()
        );
        let field = self.field(CODE_NAVIGATION.into(), TITLE.into(), about.clone());
        SettingItem::render(move |_, _, cx| {
            field(column().child(status("proofread-code-about", about.clone(), cx)))
        })
        .id(row_id(CODE_NAVIGATION))
        .keywords([TITLE, "go to definition, find uses, references, LSP"])
    }

    fn server_row(&self, language: Language, cx: &App) -> SettingItem {
        let at = Field::LanguageServer(language);
        let name = server_name(language);
        let help = format!("Looks for {} when empty.", looked_for(language));
        let mut about = self.about_typed(&at, help);
        let problem = self.servers.problems.get(&language).cloned();
        about.problem = about.problem.or(problem);
        let field = self.typed_field(&at, &name, TEXT_WIDTH);
        self.row(
            name,
            &language_server(language.token()),
            about,
            path_words,
            move |_, _, cx| div().max_w_full().children(field(cx)).into_any_element(),
            cx,
        )
    }

    fn allowed_repositories(&self, cx: &App) -> Vec<SettingItem> {
        let approvals = self.code_approvals.read(cx);
        let mut rows = Vec::new();
        if let Some(problem) = approvals.problem().map(str::to_owned) {
            rows.push(
                SettingItem::render(move |_, _, cx| {
                    alert("proofread-code-approvals-problem", problem.clone(), cx)
                })
                .keywords([TITLE]),
            );
        }
        let all = approvals.all();
        if all.is_empty() {
            rows.push(
                SettingItem::render(|_, _, cx| {
                    status("proofread-code-none-allowed", NONE_ALLOWED.to_owned(), cx)
                })
                .keywords([NONE_ALLOWED]),
            );
        }
        rows.extend(
            all.into_iter()
                .map(|(repository, name)| self.allowed_row(repository, name)),
        );
        rows
    }

    fn allowed_row(&self, repository: &str, name: &str) -> SettingItem {
        let this = self.this.clone();
        let wanted = self.if_wanted(&repository_row(repository));
        let keywords = [name.to_owned(), repository.to_owned()];
        let (repository, name) = (repository.to_owned(), name.to_owned());
        SettingItem::render(move |_, _, cx| {
            let (this, withdrawn) = (this.clone(), repository.clone());
            let button = Button::new(format!("proofread-code-withdraw/{repository}"))
                .small()
                .outline()
                .label("Stop allowing")
                .accessibility_label(format!("Stop allowing {name}"))
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.withdraw_repository(&withdrawn, cx))
                        .ok();
                });
            let row = wanted(div().id(format!("proofread-code-repository/{repository}")));
            named_row(row, &name, &repository, button, cx)
        })
        .keywords(keywords)
    }

    /// Its row goes, so the keyboard goes to the one beside it.
    fn withdraw_repository(&mut self, repository: &str, cx: &mut Context<Self>) {
        let all = self.code_approvals.read(cx).all();
        let at = all.iter().position(|(it, _)| *it == repository);
        let beside = at.and_then(|at| all.get(at + 1).or_else(|| all.get(at.checked_sub(1)?)));
        let next = beside.map_or_else(
            || language_server_row(Language::Go),
            |(it, _)| repository_row(it),
        );
        self.want(next, cx);
        self.code_approvals
            .update(cx, |approvals, cx| approvals.withdraw(repository, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::settings_pages::title_of;

    #[test]
    fn every_language_has_its_setting_under_its_own_name() {
        for language in Language::ALL {
            // It panics for one that the preferences do not know.
            language_server(language.token());
            assert_eq!(title_of(&language_server_row(language)), language.title());
        }
    }

    #[test]
    fn only_a_full_path_is_taken_for_a_program() {
        // A full path as this system writes one.
        let full = if cfg!(windows) {
            r"C:\tools\gopls.exe"
        } else {
            "/opt/bin/gopls"
        };
        assert_eq!(refusal(full), None);
        for path in ["gopls", "./gopls", "~/bin/gopls"] {
            assert!(refusal(path).is_some(), "{path}");
        }
    }
}
