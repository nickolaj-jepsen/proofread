//! The settings a plugin declares, on its page. Proofread draws them, and none
//! of the plugin's code has to run for it.

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::SharedString;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::SettingItem;
use proofread_extensions::PluginEntry;
use proofread_language::Language;
use proofread_preferences::{
    EDITOR_COMMAND, HANDOFF_FOLDER, Key, NumberRange, PluginSetting, SettingKind, SettingOption,
    language_server, plugin_number, plugin_switch, plugin_text,
};
use proofread_theme::{SMALL, at_base};

use super::finish_handoff::existing_folder;
use super::settings_code::{language_server_row, refusal as program_refusal};
use super::settings_editor::{EDITOR_COMMAND_ROW, refusal};
use super::settings_managed::Difference;
use super::settings_pages::{
    About, CHOOSER_UNAVAILABLE, FOLDER_WIDTH, RowName, SettingsPages, element_id, on_or_off,
    row_id, stepper,
};
use super::settings_plugins::{alert, section, status};
use super::*;

const PREFIX: &str = "plugin-setting/";

pub(super) const TEXT_WIDTH: Rems = at_base(250.);

const NUMBER_WIDTH: Rems = at_base(80.);

/// With more steps than these a number is typed.
const MOST_STEPS: f64 = 40.;

pub(super) type Place = (String, String);

pub(super) fn declared_setting(id: &str, key: &str) -> SharedString {
    format!("{PREFIX}{id}/{key}").into()
}

pub(super) fn plugin_and_key(setting: &str) -> Option<(&str, &str)> {
    setting.strip_prefix(PREFIX)?.rsplit_once('/')
}

/// Which setting is typed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Field {
    HandoffFolder,
    EditorCommand,
    LanguageServer(Language),
    Plugin(Place),
}

/// What is typed for it.
struct Typed {
    field: Entity<InputState>,
    /// The text the field was last given, to tell a change elsewhere from what
    /// is being typed.
    given: String,
    /// What was typed was taken up, perhaps as another value.
    is_taken: bool,
    /// Why what is typed does not count.
    refused: Option<String>,
    folder_is_missing: bool,
    chooser_failed: bool,
    look: Option<Task<()>>,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Declared {
    known: BTreeSet<Place>,
    typed: BTreeMap<Field, Typed>,
}

impl Declared {
    pub(super) fn has(&self, id: &str, key: &str) -> bool {
        self.known.contains(&(id.to_owned(), key.to_owned()))
    }
}

impl SettingsPages {
    /// Keeps a field for every setting that is typed, as plugins come, go and
    /// are updated.
    pub(super) fn read_declared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut known = BTreeSet::new();
        let mut typed = BTreeSet::from([Field::HandoffFolder, Field::EditorCommand]);
        typed.extend(Language::ALL.map(Field::LanguageServer));
        for entry in self.extensions.read(cx).entries() {
            for setting in entry.settings().settings() {
                let place = (entry.id().to_owned(), setting.key().to_owned());
                if is_typed(setting.kind()) {
                    typed.insert(Field::Plugin(place.clone()));
                }
                known.insert(place);
            }
        }
        self.declared.known = known;
        self.declared.typed.retain(|at, _| typed.contains(at));
        for at in typed {
            if self.declared.typed.contains_key(&at) {
                continue;
            }
            let given = self.given_text(&at, cx);
            let field = cx.new(|cx| InputState::new(window, cx).default_value(given.clone()));
            let of = at.clone();
            let events = cx.subscribe(&field, move |this, _, event, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.keep_typed_at(&of, cx);
                    this.show_refusal(&of, cx);
                }
                InputEvent::Blur => this.keep_typed_at(&of, cx),
                InputEvent::Change => {
                    if let Some(typed) = this.declared.typed.get_mut(&of)
                        && typed.refused.take().is_some()
                    {
                        cx.notify();
                    }
                }
                _ => {}
            });
            self.declared.typed.insert(
                at.clone(),
                Typed {
                    field,
                    given,
                    is_taken: false,
                    refused: None,
                    folder_is_missing: false,
                    chooser_failed: false,
                    look: None,
                    _events: events,
                },
            );
            self.look_for_folder(&at, cx);
        }
        self.follow_declared(window, cx);
        self.follow_secrets(cx);
    }

    /// The fields show a value that was changed elsewhere.
    pub(super) fn follow_declared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fields: Vec<Field> = self.declared.typed.keys().cloned().collect();
        for at in fields {
            let now = self.given_text(&at, cx);
            let Some(typed) = self.declared.typed.get_mut(&at) else {
                continue;
            };
            let shown = typed.field.read(cx).value();
            let is_taken = std::mem::take(&mut typed.is_taken);
            if now == typed.given && !is_taken {
                continue;
            }
            let is_other = now != typed.given;
            typed.given = now.clone();
            if shown != now {
                typed
                    .field
                    .update(cx, |field, cx| field.set_value(now, window, cx));
            }
            if is_other {
                typed.refused = None;
                typed.chooser_failed = false;
                self.look_for_folder(&at, cx);
            }
        }
    }

    fn setting_at(&self, place: &Place, cx: &App) -> Option<PluginSetting> {
        let entries = self.extensions.read(cx).entries().iter();
        let entry = { entries }.find(|entry| entry.id() == place.0)?;
        entry.settings().setting(&place.1).cloned()
    }

    fn kind_at(&self, at: &Field, cx: &App) -> Option<SettingKind> {
        match at {
            Field::HandoffFolder => Some(SettingKind::Folder),
            Field::EditorCommand | Field::LanguageServer(_) => Some(SettingKind::Text),
            Field::Plugin(place) => Some(self.setting_at(place, cx)?.kind().clone()),
        }
    }

    fn given_text(&self, at: &Field, cx: &App) -> String {
        let preferences = self.preferences.read(cx);
        let (id, key) = match at {
            Field::HandoffFolder => return preferences.get(&HANDOFF_FOLDER),
            Field::EditorCommand => return preferences.get(&EDITOR_COMMAND).unwrap_or_default(),
            Field::LanguageServer(language) => {
                let key = language_server(language.token());
                return preferences.get(&key).unwrap_or_default();
            }
            Field::Plugin(place) => place,
        };
        match self.kind_at(at, cx) {
            Some(SettingKind::Number(_)) => preferences
                .get(&plugin_number(id, key))
                .map(|number| number.to_string()),
            _ => preferences.get(&plugin_text(id, key)),
        }
        .unwrap_or_default()
    }

    /// `None` puts it back to what it is when nothing is chosen.
    fn set_text(&mut self, at: &Field, text: Option<String>, cx: &mut Context<Self>) {
        self.preferences
            .update(cx, |preferences, cx| match (at, text) {
                (Field::HandoffFolder, Some(text)) => preferences.set(&HANDOFF_FOLDER, &text, cx),
                (Field::HandoffFolder, None) => preferences.reset(&HANDOFF_FOLDER, cx),
                (Field::EditorCommand, Some(text)) => {
                    preferences.set(&EDITOR_COMMAND, &Some(text), cx);
                }
                (Field::EditorCommand, None) => preferences.reset(&EDITOR_COMMAND, cx),
                (Field::LanguageServer(language), text) => {
                    let key = language_server(language.token());
                    match text {
                        Some(text) => preferences.set(&key, &Some(text), cx),
                        None => preferences.reset(&key, cx),
                    }
                }
                (Field::Plugin((id, key)), Some(text)) => {
                    preferences.set(&plugin_text(id, key), &Some(text), cx);
                }
                (Field::Plugin((id, key)), None) => preferences.reset(&plugin_text(id, key), cx),
            });
    }

    /// Text counts once it is entered or the field is left.
    pub(super) fn keep_typed(&mut self, cx: &mut Context<Self>) {
        let fields: Vec<Field> = self.declared.typed.keys().cloned().collect();
        for at in fields {
            self.keep_typed_at(&at, cx);
        }
        self.keep_patterns(cx);
    }

    fn keep_typed_at(&mut self, at: &Field, cx: &mut Context<Self>) {
        let Some((kind, typed)) = self.kind_at(at, cx).zip(self.declared.typed.get_mut(at)) else {
            return;
        };
        let text = typed.field.read(cx).value().trim().to_owned();
        if text == typed.given {
            self.look_for_folder(at, cx);
            return;
        }
        if text.is_empty() {
            typed.is_taken = true;
            return self.set_text(at, None, cx);
        }
        let own = match at {
            Field::EditorCommand => refusal(&text),
            Field::LanguageServer(_) => program_refusal(&text),
            _ => None,
        };
        let refused = match (&kind, at) {
            _ if let Some(why) = own => why,
            (SettingKind::Number(range), Field::Plugin((id, key))) => match number_in(&text, range)
            {
                Ok(number) => {
                    typed.is_taken = true;
                    return self.set(&plugin_number(id, key), &Some(number), cx);
                }
                Err(why) => why,
            },
            _ if kind.accepts(&text.as_str().into()) => {
                typed.is_taken = true;
                return self.set_text(at, Some(text), cx);
            }
            (SettingKind::Folder, _) => {
                "It has to be a full path, or one that starts with ~/.".to_owned()
            }
            _ => "It is too long, or holds characters that cannot be seen.".to_owned(),
        };
        typed.refused = Some(format!("What is typed does not count. {refused}"));
        cx.notify();
    }

    /// Why it does not count is said under the field, which can be below the
    /// edge of the page.
    fn show_refusal(&mut self, at: &Field, cx: &mut Context<Self>) {
        let typed = self.declared.typed.get(at);
        if typed.is_some_and(|typed| typed.refused.is_some()) {
            let row = match at {
                Field::HandoffFolder => "handoff-folder".into(),
                Field::EditorCommand => EDITOR_COMMAND_ROW.into(),
                Field::LanguageServer(language) => language_server_row(*language),
                Field::Plugin((id, key)) => declared_setting(id, key),
            };
            self.state
                .update(cx, |state, cx| state.reveal_item(row_id(&row), cx));
        }
    }

    pub(super) fn look_for_folders(&mut self, cx: &mut Context<Self>) {
        let fields: Vec<Field> = self.declared.typed.keys().cloned().collect();
        for at in fields {
            self.look_for_folder(&at, cx);
        }
    }

    /// Off the interface's thread: the folder can be on a disk that is slow to
    /// answer.
    fn look_for_folder(&mut self, at: &Field, cx: &mut Context<Self>) {
        let is_folder = self.kind_at(at, cx) == Some(SettingKind::Folder);
        let Some(typed) = self.declared.typed.get_mut(at).filter(|_| is_folder) else {
            return;
        };
        let folder = typed.given.clone();
        if folder.is_empty() {
            typed.folder_is_missing = false;
            return;
        }
        let at = at.clone();
        typed.look = Some(cx.spawn(async move |this, cx| {
            let missing = cx
                .background_spawn(async move { existing_folder(&folder).is_none() })
                .await;
            this.update(cx, |this, cx| {
                if let Some(typed) = this.declared.typed.get_mut(&at)
                    && typed.folder_is_missing != missing
                {
                    typed.folder_is_missing = missing;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn choose_folder_for(&mut self, at: &Field, window: &mut Window, cx: &mut Context<Self>) {
        let at = at.clone();
        self.choose_folder(window, cx, move |this, chosen, cx| {
            if let Some(typed) = this.declared.typed.get_mut(&at) {
                typed.chooser_failed = chosen.is_none();
                typed.refused = None;
                typed.is_taken = chosen.is_some();
            }
            if chosen.is_some() {
                this.set_text(&at, chosen, cx);
                this.look_for_folder(&at, cx);
            }
        });
    }

    pub(super) fn folder_row<T: PartialEq + 'static>(
        &self,
        at: Field,
        name: RowName,
        key: &Key<T>,
        help: String,
        words: impl Fn(&T) -> String,
        cx: &App,
    ) -> SettingItem {
        let about = self.about_typed(&at, help);
        let field = self.typed_field(&at, &name, FOLDER_WIDTH);
        let this = self.this.clone();
        let (choose, title) = (
            element_id("proofread-setting-choose", &name.id),
            name.title.clone(),
        );
        let control = move |stacked: bool, _: &mut Window, cx: &mut App| {
            let (pages, at) = (this.clone(), at.clone());
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .when(stacked, |row| row.w_full())
                .children(field(cx))
                .child(
                    Button::new(choose.clone())
                        .small()
                        .outline()
                        .label("Choose folder…")
                        .accessibility_label(format!("{title}: choose folder…"))
                        .on_click(move |_, window, cx| {
                            pages
                                .update(cx, |pages, cx| pages.choose_folder_for(&at, window, cx))
                                .ok();
                        }),
                )
                .into_any_element()
        };
        self.row(name, key, about, words, control, cx)
    }

    /// Nothing for a plugin that declares nothing.
    pub(super) fn declared_settings(
        &self,
        id: &str,
        is_waiting: bool,
        cx: &App,
    ) -> Vec<SettingItem> {
        let host = self.extensions.read(cx);
        let Some(entry) = host.entries().iter().find(|entry| entry.id() == id) else {
            return Vec::new();
        };
        let mut rows: Vec<SettingItem> = entry
            .settings()
            .settings()
            .iter()
            .map(|setting| self.declared_row(entry, setting, cx))
            .collect();
        let has_settings = !rows.is_empty();
        rows.extend(self.unasked_secrets_row(entry, cx));
        for (at, problem) in entry.settings().problems().iter().enumerate() {
            let (id, words) = (
                format!("proofread-plugin-setting-problem-{at}/{id}"),
                problem.clone(),
            );
            rows.push(
                SettingItem::render(move |_, _, cx| alert(id.clone(), words.clone(), cx))
                    .keywords([problem.clone()]),
            );
        }
        if rows.is_empty() {
            return rows;
        }
        if is_waiting && has_settings {
            let id = format!("proofread-plugin-settings-before/{id}");
            rows.insert(
                0,
                SettingItem::render(move |_, _, cx| {
                    let words = "You can fill these in before any of its code runs.";
                    status(id.clone(), words.to_owned(), cx)
                }),
            );
        }
        if has_settings && host.handoff_formats().iter().any(|it| it.plugin() == id) {
            let id = format!("proofread-plugin-settings-next/{id}");
            rows.push(SettingItem::render(move |_, _, cx| {
                let words = "Changes apply to the next handoff you prepare.";
                status(id.clone(), words.to_owned(), cx)
            }));
        }
        section("Settings", rows)
    }

    fn declared_row(&self, entry: &PluginEntry, setting: &PluginSetting, cx: &App) -> SettingItem {
        let place = (entry.id().to_owned(), setting.key().to_owned());
        let name = RowName {
            id: declared_setting(&place.0, &place.1),
            title: setting.title().to_owned().into(),
        };
        let preferences = self.preferences.read(cx);
        let (id, key) = (place.0.as_str(), place.1.as_str());
        let about = |is_set: bool| about(setting, is_set);
        match setting.kind() {
            SettingKind::Switch => {
                let key = plugin_switch(id, key);
                let is_on = preferences.get(&key);
                let switch = self.switch(name.clone(), &key, is_on);
                self.row(name, &key, about(true), on_or_off, switch, cx)
            }
            SettingKind::Choice(options) => {
                let key = plugin_text(id, key);
                let chosen = preferences.get(&key);
                let offered = options.iter().map(|option| {
                    let is_chosen = chosen.as_ref() == Some(&option.value);
                    let title = option.title.clone().into();
                    (title, Some(option.value.clone()), is_chosen)
                });
                let shown = title_among(options, chosen.as_deref());
                let choice = self.choice(name.clone(), &key, shown.into(), offered.collect());
                let words = |value: &Option<String>| title_among(options, value.as_deref());
                self.row(name, &key, about(chosen.is_some()), words, choice, cx)
            }
            SettingKind::Number(range) if steps(range) <= MOST_STEPS => {
                let key = plugin_number(id, key);
                let number = preferences.get(&key);
                let words = number_words(range);
                let shown = words(&number);
                let control = {
                    let (preferences, range) = (self.preferences.clone(), range.clone());
                    let (name, key) = (name.clone(), key.clone());
                    move |_: bool, _: &mut Window, cx: &mut App| {
                        let choose = |to: f64| {
                            let (preferences, key) = (preferences.clone(), key.clone());
                            move |cx: &mut App| {
                                preferences.update(cx, |preferences, cx| {
                                    preferences.set(&key, &Some(to), cx);
                                });
                            }
                        };
                        stepper(
                            &name.id,
                            &name.title,
                            shown.clone(),
                            range.step(number, false).map(choose),
                            range.step(number, true).map(choose),
                            cx,
                        )
                    }
                };
                self.row(name, &key, about(number.is_some()), words, control, cx)
            }
            SettingKind::Number(range) => {
                let key = plugin_number(id, key);
                let unit = range.unit.clone();
                let reach = format!("From {} to {}.", range.min, range.words(range.max));
                let help = [about(preferences.get(&key).is_some()), reach];
                let help = help.into_iter().filter(|part| !part.is_empty());
                let at = Field::Plugin(place);
                let about = self.about_typed(&at, help.collect::<Vec<_>>().join(" "));
                let field = self.typed_field(&at, &name, NUMBER_WIDTH);
                let control = move |_: bool, _: &mut Window, cx: &mut App| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(field(cx))
                        .children(unit.clone().map(|unit| div().text_size(SMALL).child(unit)))
                        .into_any_element()
                };
                self.row(name, &key, about, number_words(range), control, cx)
            }
            SettingKind::Text => {
                let key = plugin_text(id, key);
                let help = about(preferences.get(&key).is_some());
                let at = Field::Plugin(place);
                let field = self.typed_field(&at, &name, TEXT_WIDTH);
                let about = self.about_typed(&at, help);
                let control = move |_: bool, _: &mut Window, cx: &mut App| {
                    div().max_w_full().children(field(cx)).into_any_element()
                };
                self.row(name, &key, about, text_words, control, cx)
            }
            SettingKind::Folder => {
                let key = plugin_text(id, key);
                let help = about(preferences.get(&key).is_some());
                self.folder_row(Field::Plugin(place), name, &key, help, text_words, cx)
            }
            SettingKind::Secret => self.secret_row(entry, setting, cx),
        }
    }

    /// None for a secret, which is in no settings file.
    pub(super) fn declared_difference(
        &self,
        entry: &PluginEntry,
        setting: &PluginSetting,
        cx: &App,
    ) -> Option<Difference> {
        let (id, key) = (entry.id(), setting.key());
        let name = RowName {
            id: declared_setting(id, key),
            title: format!("{}: {}", entry.name(), setting.title()).into(),
        };
        match setting.kind() {
            SettingKind::Switch => self.difference(name, &plugin_switch(id, key), on_or_off, cx),
            SettingKind::Choice(options) => {
                let words = |value: &Option<String>| title_among(options, value.as_deref());
                self.difference(name, &plugin_text(id, key), words, cx)
            }
            SettingKind::Number(range) => {
                self.difference(name, &plugin_number(id, key), number_words(range), cx)
            }
            SettingKind::Text | SettingKind::Folder => {
                self.difference(name, &plugin_text(id, key), text_words, cx)
            }
            SettingKind::Secret => None,
        }
    }

    pub(super) fn typed_field(
        &self,
        at: &Field,
        name: &RowName,
        width: Rems,
    ) -> impl Fn(&App) -> Option<AnyElement> + 'static + use<> {
        let typed = self.declared.typed.get(at);
        let field = typed.map(|it| it.field.clone());
        let is_refused = typed.is_some_and(|it| it.refused.is_some());
        let name = name.clone();
        move |cx: &App| {
            let field = field.as_ref()?;
            let input = Input::new(field)
                .when(is_refused, |input| input.border_color(cx.theme().danger))
                .id(element_id("proofread-setting", &name.id))
                .small()
                .w(width)
                .max_w_full()
                .aria_label(name.title.clone());
            Some(input.into_any_element())
        }
    }

    /// With what is to be said of the text in its field.
    pub(super) fn about_typed(&self, at: &Field, help: String) -> About {
        let Some(typed) = self.declared.typed.get(at) else {
            return help.into();
        };
        let chooser = typed.chooser_failed.then(|| CHOOSER_UNAVAILABLE.to_owned());
        let problem = typed.refused.clone().or(chooser);
        let missing = typed
            .folder_is_missing
            .then(|| format!("There is no folder {}.", typed.given));
        let help = match missing {
            Some(missing) if *at == Field::HandoffFolder => {
                format!("{missing} Saving starts in your home folder until there is.")
            }
            Some(missing) if help.is_empty() => missing,
            Some(missing) => format!("{help}\n{missing}"),
            None => help,
        };
        About { help, problem }
    }
}

pub(super) fn about(setting: &PluginSetting, is_set: bool) -> String {
    let is_wanted = setting.is_required() && !is_set;
    [
        is_wanted.then_some("Required, and not set."),
        setting.description(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

fn is_typed(kind: &SettingKind) -> bool {
    match kind {
        SettingKind::Text | SettingKind::Folder => true,
        SettingKind::Number(range) => steps(range) > MOST_STEPS,
        _ => false,
    }
}

fn steps(range: &NumberRange) -> f64 {
    (range.max - range.min) / range.step
}

/// The nearest number it accepts.
fn number_in(typed: &str, range: &NumberRange) -> Result<f64, String> {
    match typed.replace(',', ".").parse::<f64>() {
        Ok(number) if number.is_finite() => Ok(range.nearest(number)),
        _ => Err(format!(
            "It has to be a number from {} to {}.",
            range.min, range.max
        )),
    }
}

const NOT_SET: &str = "Not set";

fn number_words(range: &NumberRange) -> impl Fn(&Option<f64>) -> String + 'static + use<> {
    let range = range.clone();
    move |number| number.map_or_else(|| NOT_SET.to_owned(), |number| range.words(number))
}

fn text_words(text: &Option<String>) -> String {
    text.clone().unwrap_or_else(|| NOT_SET.to_owned())
}

fn title_among(options: &[SettingOption], value: Option<&str>) -> String {
    let chosen = options
        .iter()
        .find(|option| Some(option.value.as_str()) == value);
    chosen.map_or(NOT_SET, |option| &option.title).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_number_is_brought_into_its_range() {
        let range = NumberRange {
            min: 1.,
            max: 500.,
            step: 1.,
            unit: None,
        };
        assert_eq!(number_in("20", &range), Ok(20.));
        assert_eq!(number_in("2,4", &range), Ok(2.));
        assert_eq!(number_in("9000", &range), Ok(500.));
        assert_eq!(number_in("-3", &range), Ok(1.));
        for typed in ["many", "NaN", "inf", ""] {
            assert!(number_in(typed, &range).is_err(), "{typed}");
        }
    }

    #[test]
    fn the_id_of_a_setting_tells_its_plugin_and_key() {
        let setting = declared_setting("dev.example.one", "api_key");
        assert_eq!(
            plugin_and_key(&setting),
            Some(("dev.example.one", "api_key"))
        );
        assert_eq!(plugin_and_key("theme"), None);
    }
}
