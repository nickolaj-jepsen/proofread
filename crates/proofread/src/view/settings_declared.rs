//! The settings a plugin declares, on its page. Proofread draws them, and none
//! of the plugin's code has to run for it.

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::SharedString;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::SettingItem;
use proofread_extensions::PluginEntry;
use proofread_preferences::{
    NumberRange, PluginSetting, SettingKind, SettingOption, plugin_number, plugin_switch,
    plugin_text,
};
use proofread_theme::{SMALL, at_base};

use super::finish_handoff::existing_folder;
use super::settings_pages::{
    CHOOSER_UNAVAILABLE, FOLDER_WIDTH, RowName, SettingsPages, element_id, on_or_off, stepper,
};
use super::settings_plugins::{alert, section, status};
use super::*;

const PREFIX: &str = "plugin-setting/";

const TEXT_WIDTH: Rems = at_base(250.);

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

/// A setting whose value is typed.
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
    typed: BTreeMap<Place, Typed>,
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
        let mut typed = BTreeSet::new();
        for entry in self.extensions.read(cx).entries() {
            for setting in entry.settings().settings() {
                let place = (entry.id().to_owned(), setting.key().to_owned());
                if is_typed(setting.kind()) {
                    typed.insert(place.clone());
                }
                known.insert(place);
            }
        }
        self.declared.known = known;
        self.declared.typed.retain(|place, _| typed.contains(place));
        for place in typed {
            if self.declared.typed.contains_key(&place) {
                continue;
            }
            let given = self.given_text(&place, cx);
            let field = cx.new(|cx| InputState::new(window, cx).default_value(given.clone()));
            let of = place.clone();
            let events = cx.subscribe(&field, move |this, _, event, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.keep_typed_at(&of, cx),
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
                place.clone(),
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
            self.look_for_declared_folder(&place, cx);
        }
        self.follow_declared(window, cx);
        self.follow_secrets(cx);
    }

    /// The fields show a value that was changed elsewhere.
    pub(super) fn follow_declared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let places: Vec<Place> = self.declared.typed.keys().cloned().collect();
        for place in places {
            let now = self.given_text(&place, cx);
            let Some(typed) = self.declared.typed.get_mut(&place) else {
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
                self.look_for_declared_folder(&place, cx);
            }
        }
    }

    fn setting_at(&self, place: &Place, cx: &App) -> Option<PluginSetting> {
        let entries = self.extensions.read(cx).entries().iter();
        let entry = { entries }.find(|entry| entry.id() == place.0)?;
        entry.settings().setting(&place.1).cloned()
    }

    fn given_text(&self, place: &Place, cx: &App) -> String {
        let preferences = self.preferences.read(cx);
        let (id, key) = place;
        match self.setting_at(place, cx).as_ref().map(PluginSetting::kind) {
            Some(SettingKind::Number(_)) => preferences
                .get(&plugin_number(id, key))
                .map(|number| number.to_string()),
            _ => preferences.get(&plugin_text(id, key)),
        }
        .unwrap_or_default()
    }

    pub(super) fn keep_typed_for_plugins(&mut self, cx: &mut Context<Self>) {
        let places: Vec<Place> = self.declared.typed.keys().cloned().collect();
        for place in places {
            self.keep_typed_at(&place, cx);
        }
    }

    fn keep_typed_at(&mut self, place: &Place, cx: &mut Context<Self>) {
        let Some((setting, typed)) = self
            .setting_at(place, cx)
            .zip(self.declared.typed.get_mut(place))
        else {
            return;
        };
        let text = typed.field.read(cx).value().trim().to_owned();
        if text == typed.given {
            self.look_for_declared_folder(place, cx);
            return;
        }
        let (id, key) = place;
        let taken = match setting.kind() {
            _ if text.is_empty() => {
                typed.is_taken = true;
                self.preferences.update(cx, |preferences, cx| {
                    preferences.reset(&plugin_text(id, key), cx);
                });
                return;
            }
            SettingKind::Number(range) => number_in(&text, range).map(Choice::Number),
            _ if setting.accepts(&text.as_str().into()) => Ok(Choice::Text(text)),
            SettingKind::Folder => {
                Err("It has to be a full path, or one that starts with ~/.".to_owned())
            }
            _ => Err("It is too long, or holds characters that cannot be seen.".to_owned()),
        };
        match taken {
            Ok(choice) => {
                typed.is_taken = true;
                match choice {
                    Choice::Number(number) => self.set(&plugin_number(id, key), &Some(number), cx),
                    Choice::Text(text) => self.set(&plugin_text(id, key), &Some(text), cx),
                }
            }
            Err(why) => {
                typed.refused = Some(format!("What is typed does not count. {why}"));
                cx.notify();
            }
        }
    }

    pub(super) fn look_for_declared_folders(&mut self, cx: &mut Context<Self>) {
        let places: Vec<Place> = self.declared.typed.keys().cloned().collect();
        for place in places {
            self.look_for_declared_folder(&place, cx);
        }
    }

    fn look_for_declared_folder(&mut self, place: &Place, cx: &mut Context<Self>) {
        let is_folder = self
            .setting_at(place, cx)
            .is_some_and(|setting| *setting.kind() == SettingKind::Folder);
        let Some(typed) = self.declared.typed.get_mut(place).filter(|_| is_folder) else {
            return;
        };
        let folder = typed.given.clone();
        if folder.is_empty() {
            typed.folder_is_missing = false;
            return;
        }
        let place = place.clone();
        typed.look = Some(cx.spawn(async move |this, cx| {
            let missing = cx
                .background_spawn(async move { existing_folder(&folder).is_none() })
                .await;
            this.update(cx, |this, cx| {
                if let Some(typed) = this.declared.typed.get_mut(&place)
                    && typed.folder_is_missing != missing
                {
                    typed.folder_is_missing = missing;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn choose_declared_folder(
        &mut self,
        place: &Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = place.clone();
        self.choose_folder(window, cx, move |this, chosen, cx| {
            if let Some(typed) = this.declared.typed.get_mut(&place) {
                typed.chooser_failed = chosen.is_none();
                typed.refused = None;
                typed.is_taken = chosen.is_some();
            }
            if chosen.is_some() {
                this.set(&plugin_text(&place.0, &place.1), &chosen, cx);
            }
        });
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
            .filter_map(|setting| self.declared_row(entry, setting, cx))
            .collect();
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
        if is_waiting {
            let id = format!("proofread-plugin-settings-before/{id}");
            rows.insert(
                0,
                SettingItem::render(move |_, _, cx| {
                    let words = "You can fill these in before any of its code runs.";
                    status(id.clone(), words.to_owned(), cx)
                }),
            );
        }
        if host.handoff_formats().iter().any(|it| it.plugin() == id) {
            let id = format!("proofread-plugin-settings-next/{id}");
            rows.push(SettingItem::render(move |_, _, cx| {
                let words = "Changes apply to the next handoff you prepare.";
                status(id.clone(), words.to_owned(), cx)
            }));
        }
        section("Settings", rows)
    }

    fn declared_row(
        &self,
        entry: &PluginEntry,
        setting: &PluginSetting,
        cx: &App,
    ) -> Option<SettingItem> {
        let place = (entry.id().to_owned(), setting.key().to_owned());
        let name = RowName {
            id: declared_setting(&place.0, &place.1),
            title: setting.title().to_owned().into(),
        };
        let preferences = self.preferences.read(cx);
        let (id, key) = (place.0.as_str(), place.1.as_str());
        let about = |is_set: bool| about(setting, is_set);
        Some(match setting.kind() {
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
                let about = self.about_typed(&place, about(preferences.get(&key).is_some()));
                let field = self.typed_field(&place, &name, NUMBER_WIDTH)?;
                let control = move |_: bool, _: &mut Window, _: &mut App| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(field())
                        .children(unit.clone().map(|unit| div().text_size(SMALL).child(unit)))
                        .into_any_element()
                };
                self.row(name, &key, about, number_words(range), control, cx)
            }
            SettingKind::Text => {
                let key = plugin_text(id, key);
                let about = self.about_typed(&place, about(preferences.get(&key).is_some()));
                let field = self.typed_field(&place, &name, TEXT_WIDTH)?;
                let control = move |_: bool, _: &mut Window, _: &mut App| field();
                self.row(name, &key, about, text_words, control, cx)
            }
            SettingKind::Folder => {
                let key = plugin_text(id, key);
                let about = self.about_typed(&place, about(preferences.get(&key).is_some()));
                let field = self.typed_field(&place, &name, FOLDER_WIDTH)?;
                let this = self.this.clone();
                let (choose, title) = (
                    element_id("proofread-setting-choose", &name.id),
                    name.title.clone(),
                );
                let control = move |stacked: bool, _: &mut Window, _: &mut App| {
                    let (pages, place) = (this.clone(), place.clone());
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .when(stacked, |row| row.w_full())
                        .child(field())
                        .child(
                            Button::new(choose.clone())
                                .small()
                                .outline()
                                .label("Choose folder…")
                                .accessibility_label(format!("Choose folder for {title}…"))
                                .on_click(move |_, window, cx| {
                                    pages
                                        .update(cx, |pages, cx| {
                                            pages.choose_declared_folder(&place, window, cx);
                                        })
                                        .ok();
                                }),
                        )
                        .into_any_element()
                };
                self.row(name, &key, about, text_words, control, cx)
            }
            SettingKind::Secret => self.secret_row(entry, setting, cx),
        })
    }

    fn typed_field(
        &self,
        place: &Place,
        name: &RowName,
        width: Rems,
    ) -> Option<impl Fn() -> AnyElement + 'static + use<>> {
        let field = self.declared.typed.get(place)?.field.clone();
        let name = name.clone();
        Some(move || {
            Input::new(&field)
                .id(element_id("proofread-setting", &name.id))
                .small()
                .w(width)
                .max_w_full()
                .aria_label(name.title.clone())
                .into_any_element()
        })
    }

    /// With what is to be said of the text in its field.
    fn about_typed(&self, place: &Place, about: String) -> String {
        let Some(typed) = self.declared.typed.get(place) else {
            return about;
        };
        let said = if let Some(refused) = &typed.refused {
            refused.clone()
        } else if typed.chooser_failed {
            CHOOSER_UNAVAILABLE.to_owned()
        } else if typed.folder_is_missing {
            format!("There is no folder {}.", typed.given)
        } else {
            return about;
        };
        [about, said]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

enum Choice {
    Number(f64),
    Text(String),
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

/// The nearest number in the range.
fn number_in(typed: &str, range: &NumberRange) -> Result<f64, String> {
    match typed.replace(',', ".").parse::<f64>() {
        Ok(number) if number.is_finite() => Ok(range.clamp(number)),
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
        assert_eq!(number_in("2,5", &range), Ok(2.5));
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
