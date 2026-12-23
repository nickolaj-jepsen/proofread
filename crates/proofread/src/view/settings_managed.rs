//! What runs until restart in place of what the settings files say.

use std::rc::Rc;

use gpui_kit::component::setting::{SelectIndex, SettingItem, SettingPage};
use gpui_kit::{Div, SharedString, Stateful};
use proofread_language::Language;
use proofread_preferences::{
    CHECK_PULL_REQUESTS, CODE_FONT, CODE_SIZE, COVERAGE, EDITOR, EDITOR_COMMAND, FINISH_ON,
    HANDOFF_FOLDER, HANDOFF_FORMAT, INTERFACE_SIZE, Keeping, Key, NOTIFY_BRANCH,
    NOTIFY_PULL_REQUEST, NOTIFY_REVIEW_REQUESTS, NOTIFY_RUNS, Preferences, Standing, THEME,
    UNCHANGED_LINES, WRAP_LINES, language_server, plugin_on,
};

use super::settings_code::{path_words, server_name};
use super::settings_editor::editor_words;
use super::settings_pages::{
    FIRST_PAGES, MANAGED_FILE, PREFERENCES_FILE, RowName, SettingsPages, coverage_words,
    format_choice_words, heading_beside, lines_words, on_or_off, percent, row_id, start_words,
    theme_words, under_drawn_heading,
};
use super::settings_plugins::{
    Waits, apply_now, column, plugin_setting, section, status, whole_page,
};
use super::*;

/// The setting the palette names when it means the page.
pub(super) const MANAGED: &str = "managed";

const PAGE: usize = FIRST_PAGES;

/// What the page is called: after whoever wrote `managed.json`. None when
/// nothing but a person decides what is saved.
pub(super) fn managed_page(layers: &Preferences) -> Option<SharedString> {
    if layers.has_managed() {
        Some(
            layers
                .managed_by()
                .unwrap_or(MANAGED_FILE)
                .to_owned()
                .into(),
        )
    } else {
        layers.is_read_only().then(|| PREFERENCES_FILE.into())
    }
}

#[derive(Clone)]
pub(super) struct Difference {
    name: RowName,
    words: String,
    undo: Undo,
}

type PutBack = Rc<dyn Fn(&mut AppPreferences, &mut Context<AppPreferences>)>;

#[derive(Clone)]
enum Undo {
    Setting(PutBack),
    /// What runs has to follow it, and the open review can need that.
    PluginSwitch(String),
}

/// In the words of the row: what the file says, and what runs.
fn difference_words<T>(
    standing: &Standing<T>,
    managed_by: Option<&str>,
    words: impl Fn(&T) -> String,
    running: impl Fn(&T) -> String,
) -> Option<String> {
    let declared = words(&standing.declared);
    let declared = match standing.keeping {
        _ if !standing.changed => return None,
        Keeping::Saved | Keeping::Nowhere => return None,
        Keeping::Managed => format!("{declared} in {}", managed_by.unwrap_or(MANAGED_FILE)),
        Keeping::ReadOnly { declared: true } => format!("{declared} in {PREFERENCES_FILE}"),
        Keeping::ReadOnly { declared: false } => format!("{declared} by default"),
    };
    Some(format!("{declared}, {} now", running(&standing.declared)))
}

impl SettingsPages {
    pub(super) fn difference<T: 'static>(
        &self,
        name: impl Into<RowName>,
        key: &Key<T>,
        words: impl Fn(&T) -> String,
        cx: &App,
    ) -> Option<Difference> {
        let running = |_: &T, running: &T| words(running);
        self.difference_between(name, key, &words, running, cx)
    }

    /// `running` says what runs by what the file says and what runs.
    pub(super) fn difference_between<T: 'static>(
        &self,
        name: impl Into<RowName>,
        key: &Key<T>,
        words: impl Fn(&T) -> String,
        running: impl Fn(&T, &T) -> String,
        cx: &App,
    ) -> Option<Difference> {
        let preferences = self.preferences.read(cx);
        let layers = preferences.layers();
        let runs = preferences.get(key);
        let key = key.clone();
        let now = |declared: &T| running(declared, &runs);
        Some(Difference {
            words: difference_words(&layers.standing(&key), layers.managed_by(), words, now)?,
            name: name.into(),
            undo: Undo::Setting(Rc::new(move |preferences, cx| preferences.reset(&key, cx))),
        })
    }

    /// Everything a person changed over a file, in the order of the pages.
    fn differences(&self, cx: &App) -> Vec<Difference> {
        let formats = self.extensions.read(cx).handoff_formats();
        let format = |id: &Option<String>| format_choice_words(&formats, id.as_deref());
        let server = |language: Language| {
            let key = language_server(language.token());
            self.difference(server_name(language), &key, path_words, cx)
        };
        let own = [
            self.difference("theme", &THEME, |it| theme_words(*it).to_owned(), cx),
            self.difference("interface-size", &INTERFACE_SIZE, percent, cx),
            self.difference("code-font", &CODE_FONT, Clone::clone, cx),
            self.difference("code-size", &CODE_SIZE, percent, cx),
            self.difference("wrap-lines", &WRAP_LINES, on_or_off, cx),
            self.difference(
                "coverage",
                &COVERAGE,
                |it| coverage_words(*it).to_owned(),
                cx,
            ),
            self.difference(
                "unchanged-lines",
                &UNCHANGED_LINES,
                |it| lines_words(*it).to_owned(),
                cx,
            ),
            self.patterns_difference(cx),
            self.difference("editor", &EDITOR, |it| editor_words(*it).to_owned(), cx),
            self.difference(
                "editor-command",
                &EDITOR_COMMAND,
                |it| it.clone().unwrap_or_else(|| "No command".to_owned()),
                cx,
            ),
            self.difference("check-pull-requests", &CHECK_PULL_REQUESTS, on_or_off, cx),
            server(Language::Rust),
            server(Language::TypeScript),
            server(Language::Python),
            server(Language::Go),
            self.difference(
                "finish-on",
                &FINISH_ON,
                |it| start_words(*it).to_owned(),
                cx,
            ),
            self.difference("handoff-format", &HANDOFF_FORMAT, format, cx),
            self.difference("handoff-folder", &HANDOFF_FOLDER, Clone::clone, cx),
            self.difference(
                "notify-review-requests",
                &NOTIFY_REVIEW_REQUESTS,
                on_or_off,
                cx,
            ),
            self.difference("notify-pull-request", &NOTIFY_PULL_REQUEST, on_or_off, cx),
            self.difference("notify-branch", &NOTIFY_BRANCH, on_or_off, cx),
            self.difference("notify-runs", &NOTIFY_RUNS, on_or_off, cx),
        ];
        let mut all: Vec<Difference> = own.into_iter().flatten().collect();
        for entry in self.extensions.read(cx).entries() {
            let name = RowName {
                id: plugin_setting(entry.id()),
                title: entry.name().to_owned().into(),
            };
            let switch = self.difference(name, &plugin_on(entry.id()), on_or_off, cx);
            all.extend(switch.map(|switch| Difference {
                undo: Undo::PluginSwitch(entry.id().to_owned()),
                ..switch
            }));
            let settings = entry.settings().settings().iter();
            all.extend(settings.filter_map(|setting| self.declared_difference(entry, setting, cx)));
        }
        all
    }

    /// The row that the keyboard goes to once this one is undone.
    fn row_beside(&self, id: &SharedString, cx: &App) -> SharedString {
        let all = self.differences(cx);
        let at = all.iter().position(|it| it.name.id == *id);
        at.and_then(|at| all.get(at + 1).or_else(|| all.get(at.checked_sub(1)?)))
            .map_or_else(|| MANAGED.into(), |it| managed_row(&it.name.id))
    }

    fn undo(
        &mut self,
        all: Vec<Difference>,
        next: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Its button goes, and a question takes the keyboard to its own page.
        self.want(next, cx);
        let mut switches = Vec::new();
        for difference in all {
            match difference.undo {
                Undo::Setting(undo) => self.preferences.update(cx, |it, cx| undo(it, cx)),
                Undo::PluginSwitch(id) => switches.push(id),
            }
        }
        if switches.is_empty() {
            return;
        }
        let app = self.app.clone();
        window.defer(cx, move |window, cx| {
            app.update(cx, |app, cx| {
                app.undo_plugin_switches(&switches, window, cx)
            })
            .ok();
        });
    }

    /// Keeps the page that is shown when this one comes or goes.
    pub(super) fn follow_managed_page(&mut self, cx: &mut Context<Self>) {
        let is_there = managed_page(self.preferences.read(cx).layers()).is_some();
        if std::mem::replace(&mut self.has_managed_page, is_there) == is_there {
            return;
        }
        let shown = self.state.read(cx).selected_index().page_ix;
        let page_ix = match (is_there, shown) {
            (_, ..PAGE) => return,
            (true, _) => shown + 1,
            (false, PAGE) => {
                self.want("theme".into(), cx);
                0
            }
            (false, _) => shown - 1,
        };
        let index = SelectIndex {
            page_ix,
            group_ix: None,
        };
        self.state
            .update(cx, |state, cx| state.set_selected_index(index, cx));
    }

    pub(super) fn managed(&self, cx: &App) -> Option<SettingPage> {
        let layers = self.preferences.read(cx).layers();
        let title = managed_page(layers)?;
        let lasts = "What you change lasts until restart.";
        let said = match (layers.is_managed_known(), layers.is_read_only()) {
            (true, false) => format!(
                "{title} sets some of your settings. A change to one of them lasts until restart."
            ),
            (true, true) => format!(
                "{title} sets some of your settings, and {PREFERENCES_FILE} is read-only. {lasts}"
            ),
            (false, true) => format!("{PREFERENCES_FILE} is read-only. {lasts}"),
            (false, false) => "Your changes are saved as usual.".to_owned(),
        };
        // What is wrong with the file stands above every page.
        let is_unread = layers.has_managed() && !layers.is_managed_known();
        let about = if is_unread {
            format!("Nothing in {MANAGED_FILE} counts until it can be read. {said}")
        } else {
            said
        };
        let differences = self.differences(cx);
        let waiting = self.waiting_plugins(cx);
        let none = (differences.is_empty() && waiting.is_empty() && !is_unread)
            .then(|| format!("Nothing differs from {title}."));
        let mut items = vec![self.managed_top(&title, about, none)];
        if !differences.is_empty() {
            let rows = differences.iter().map(|it| self.difference_row(it));
            let heading = self.changed_heading(&differences);
            items.extend(under_drawn_heading(heading, true, rows.collect()));
        }
        if !waiting.is_empty() {
            items.extend(section("Applied at the next start", waiting));
        }
        Some(self.page(title, IconName::Layers).group(whole_page(items)))
    }

    fn managed_top(
        &self,
        title: &SharedString,
        about: String,
        none: Option<String>,
    ) -> SettingItem {
        let field = self.field(MANAGED.into(), title.clone(), about.clone());
        let keywords = [title.to_string(), "undo, restart, managed".to_owned()];
        SettingItem::render(move |_, _, cx| {
            let none = none
                .clone()
                .map(|none| status("proofread-managed-none", none, cx));
            field(
                column()
                    .child(status("proofread-managed-about", about.clone(), cx))
                    .children(none),
            )
        })
        .id(row_id(MANAGED))
        .keywords(keywords)
    }

    fn changed_heading(&self, differences: &[Difference]) -> impl Fn(&App) -> AnyElement + 'static {
        let several = (differences.len() > 1).then(|| differences.to_vec());
        let this = self.this.clone();
        move |cx| {
            let undo_all = several.clone().map(|all| {
                let this = this.clone();
                Button::new("proofread-managed-undo-all")
                    .small()
                    .outline()
                    .label("Undo all")
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.undo(all.clone(), MANAGED.into(), window, cx);
                        })
                        .ok();
                    })
                    .into_any_element()
            });
            heading_beside("Changed until restart", undo_all, cx).into_any_element()
        }
    }

    fn difference_row(&self, difference: &Difference) -> SettingItem {
        let (this, difference) = (self.this.clone(), difference.clone());
        let RowName { id, title } = difference.name.clone();
        let words = difference.words.clone();
        let keywords = [title.to_string(), words.clone()];
        let wanted = self.if_wanted(&managed_row(&id));
        SettingItem::render(move |_, _, cx| {
            let (this, difference) = (this.clone(), difference.clone());
            let button = Button::new(format!("proofread-managed-undo/{id}"))
                .small()
                .ghost()
                .icon(IconName::Undo2)
                .label("Undo")
                .accessibility_label(format!("Undo: {title}"))
                .text_color(cx.theme().muted_foreground)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        let next = this.row_beside(&difference.name.id, cx);
                        this.undo(vec![difference.clone()], next, window, cx);
                    })
                    .ok();
                });
            let row = wanted(div().id(format!("proofread-managed-row/{id}")));
            named_row(row, &title, &words, button, cx)
        })
        .keywords(keywords)
    }

    fn waiting_plugins(&self, cx: &App) -> Vec<SettingItem> {
        let entries = self.extensions.read(cx).entries().iter();
        entries
            .filter_map(|entry| {
                let waits = self.waits(entry, cx)?;
                Some(self.waiting_row(entry.id().to_owned(), entry.name().to_owned(), waits))
            })
            .collect()
    }

    fn waiting_row(&self, id: String, name: String, waits: Waits) -> SettingItem {
        let app = self.app.clone();
        let keywords = [name.clone(), "Apply now".to_owned()];
        SettingItem::render(move |_, _, cx| {
            named_row(
                div().id(format!("proofread-managed-waits/{id}")),
                &waits.title,
                &waits.about,
                apply_now(&app, &id, &name, &waits),
                cx,
            )
        })
        .keywords(keywords)
    }
}

/// What the keyboard finds the row of a difference by.
fn managed_row(id: &str) -> SharedString {
    format!("managed/{id}").into()
}

/// Its title and words are as large as the Kit draws those of a setting.
pub(super) fn named_row(
    row: Stateful<Div>,
    title: &str,
    words: &str,
    button: Button,
    cx: &App,
) -> AnyElement {
    row.role(Role::Group)
        .test_support()
        .aria_label(format!("{title}. {words}"))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_3()
        .gap_y_1()
        .child(
            div()
                .flex_1()
                .min_w(super::settings_plugins::WORDS_WIDTH)
                .text_sm()
                .child(title.to_owned())
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(words.to_owned()),
                ),
        )
        .child(button)
        .into_any_element()
}
