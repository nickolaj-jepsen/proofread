//! The settings of a plugin that are secrets. One is entered, replaced and
//! removed here, and never shown again.

use gpui_kit::component::input::{Input, InputEvent, InputState, Paste};
use gpui_kit::component::setting::SettingItem;
use gpui_kit::component::tag::Tag;
use gpui_kit::{Focusable as _, SharedString};
use proofread_extensions::{PluginEntry, SecretFile, SecretStanding};
use proofread_preferences::{PluginSetting, SettingKind, plugin_text};
use proofread_theme::{SMALL, at_base};

use super::settings_declared::{Place, about, declared_setting};
use super::settings_pages::{
    About, MANAGED_FILE, PREFERENCES_FILE, RowName, SettingsPages, done_by, element_id,
};
use super::*;

const FIELD_WIDTH: Rems = at_base(170.);

const WHERE_IT_IS: &str = "Kept in a file only you can read. The plugin can read it too.";

const WHO_READS_IT: &str = "The plugin can read it.";

/// What is being entered. It goes with the settings when they close.
struct Form {
    place: Place,
    field: Entity<InputState>,
    /// Several lines, which the field would join into one.
    pasted: Option<String>,
    refused: Option<String>,
    is_sent: bool,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Secrets {
    form: Option<Form>,
    removing: Option<Place>,
}

impl SettingsPages {
    fn form_at(&mut self, place: &Place) -> Option<&mut Form> {
        let form = self.secrets.form.as_mut();
        form.filter(|form| form.place == *place)
    }

    fn open_secret(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste or type it")
                .masked(true)
        });
        let of = place.clone();
        let events = cx.subscribe(&field, move |this, _, event, cx| match event {
            InputEvent::PressEnter { .. } => this.save_secret(&of, cx),
            InputEvent::Change => {
                let refused = this.form_at(&of).and_then(|form| form.refused.take());
                if refused.is_some() {
                    cx.notify();
                }
            }
            _ => {}
        });
        field.focus_handle(cx).focus(window, cx);
        self.secrets.form = Some(Form {
            place,
            field,
            pasted: None,
            refused: None,
            is_sent: false,
            _events: events,
        });
        cx.notify();
    }

    fn close_secret(&mut self, place: &Place, cx: &mut Context<Self>) {
        self.secrets.form.take_if(|form| form.place == *place);
        self.want(declared_setting(&place.0, &place.1), cx);
    }

    /// Takes a key of several lines from the clipboard as it is.
    fn paste_secret(&mut self, place: &Place, cx: &mut Context<Self>) -> bool {
        let pasted = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(pasted) = pasted.filter(|text| text.trim().contains(['\n', '\r'])) else {
            return false;
        };
        let Some(form) = self.form_at(place).filter(|form| !form.is_sent) else {
            return false;
        };
        form.pasted = Some(pasted);
        form.refused = None;
        self.want(declared_setting(&place.0, &place.1), cx);
        true
    }

    fn save_secret(&mut self, place: &Place, cx: &mut Context<Self>) {
        let Some(form) = self.form_at(place).filter(|form| !form.is_sent) else {
            return;
        };
        let text = match &form.pasted {
            Some(pasted) => pasted.clone(),
            None => form.field.read(cx).value().to_string(),
        };
        let entered = self.extensions.update(cx, |host, cx| {
            host.enter_secret(&place.0, &place.1, &text, cx)
        });
        if let Some(form) = self.form_at(place) {
            form.is_sent = entered.is_ok();
            form.refused = entered.err();
        }
        cx.notify();
    }

    fn remove_secret(&mut self, place: Place, cx: &mut Context<Self>) {
        self.extensions
            .update(cx, |host, cx| host.remove_secret(&place.0, &place.1, cx));
        self.secrets.removing = Some(place);
        cx.notify();
    }

    fn delete_from_preferences(
        &mut self,
        (id, key): Place,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preferences.update(cx, |preferences, cx| {
            preferences.reset(&plugin_text(&id, &key), cx);
        });
        self.want(declared_setting(&id, &key), cx);
    }

    /// What is kept for a plugin that declares it no longer, so that it can be
    /// removed before the plugin is.
    pub(super) fn unasked_secrets_row(&self, entry: &PluginEntry, cx: &App) -> Option<SettingItem> {
        let host = self.extensions.read(cx);
        let keys = host.unasked_secrets(entry.id());
        if keys.is_empty() {
            return None;
        }
        let id: SharedString = format!("plugin-secrets-unasked/{}", entry.id()).into();
        let standings = keys.iter().map(|key| host.secret(entry.id(), key));
        let (changing, problems): (Vec<bool>, Vec<Option<String>>) = standings
            .map(|standing| (standing.is_changing, standing.problem))
            .unzip();
        let is_changing = changing.contains(&true);
        let problems: Vec<String> = problems.into_iter().flatten().collect();
        let name = RowName {
            id: id.clone(),
            title: "Secrets it does not ask for now".into(),
        };
        let about = About {
            help: format!("Still kept from before: {}.", keys.join(", ")),
            problem: (!problems.is_empty()).then(|| problems.join("\n")),
        };
        let (this, plugin) = (self.this.clone(), entry.id().to_owned());
        Some(self.plain_row(name, about, None, move |_, _, _| {
            let (this, plugin, keys) = (this.clone(), plugin.clone(), keys.clone());
            Button::new(element_id("proofread-secret-remove", &id))
                .small()
                .outline()
                .label("Remove")
                .accessibility_label("Remove the secrets it does not ask for now")
                .disabled(is_changing)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.extensions.update(cx, |host, cx| {
                            for key in &keys {
                                host.remove_secret(&plugin, key, cx);
                            }
                        });
                        // The row goes with what it removes.
                        this.state.focus_handle(cx).focus(window, cx);
                    })
                    .ok();
                })
                .into_any_element()
        }))
    }

    /// What was sent is saved or not, and only then is it said to be.
    pub(super) fn follow_secrets(&mut self, cx: &mut Context<Self>) {
        let host = self.extensions.read(cx);
        let standing = |place: &Place| host.secret(&place.0, &place.1);
        let is_known = |place: &Place| {
            let mut entries = host.entries().iter();
            entries
                .find(|entry| entry.id() == place.0)
                .and_then(|entry| entry.settings().setting(&place.1))
                .is_some_and(|setting| *setting.kind() == SettingKind::Secret)
        };
        let mut settled = None;
        if let Some(form) = &mut self.secrets.form {
            let now = standing(&form.place);
            if !is_known(&form.place) || now.file.is_some() {
                self.secrets.form = None;
            } else if form.is_sent && !now.is_changing {
                if now.problem.is_some() {
                    form.is_sent = false;
                } else {
                    settled = self.secrets.form.take().map(|form| form.place);
                }
            }
        }
        let removed = &mut self.secrets.removing;
        let settled = settled.or(removed.take_if(|place| !standing(place).is_changing));
        if let Some((id, key)) = settled {
            self.want(declared_setting(&id, &key), cx);
        }
    }

    /// What is said of a value that stands in a settings file, and whether it
    /// can be deleted from there.
    fn values_not_used(&self, (id, key): &Place, cx: &App) -> (Vec<String>, bool) {
        let layers = self.preferences.read(cx).layers();
        let is_saved = layers.saved_plugin_settings(id).contains(&key.as_str());
        let said = [
            (MANAGED_FILE, layers.is_in_managed(id, key)),
            (PREFERENCES_FILE, is_saved),
        ]
        .into_iter()
        .filter(|(_, is_there)| *is_there)
        .map(|(file, _)| {
            format!("{file} holds a value for it, which is not used and not kept secret.")
        });
        (said.collect(), is_saved && !layers.is_read_only())
    }

    /// Whoever wrote `managed.json` says where it is, so nothing is entered or
    /// removed here.
    fn secret_from_file(
        &self,
        place: Place,
        setting: &PluginSetting,
        file: &SecretFile,
        standing: &SecretStanding,
        cx: &App,
    ) -> SettingItem {
        let set_by = done_by("set", self.preferences.read(cx).layers().managed_by());
        let from = match &file.path {
            Some(path) => format!("Read from {path}, {set_by}."),
            None => format!("Read from a file, {set_by}."),
        };
        let kept = file
            .has_entered
            .then(|| "The one entered here before is kept, and not used.".to_owned());
        let is_wanted = !standing.is_set && !file.is_being_read;
        let help = [about(setting, !is_wanted), from].into_iter().chain(kept);
        let help: Vec<String> = help.filter(|part| !part.is_empty()).collect();
        let (not_used, is_deletable) = self.values_not_used(&place, cx);
        let problems: Vec<String> = standing
            .problem
            .clone()
            .into_iter()
            .chain(not_used)
            .collect();
        let about = About {
            help: help.join(" "),
            problem: (!problems.is_empty()).then(|| problems.join("\n")),
        };
        let id = declared_setting(&place.0, &place.1);
        let title: SharedString = setting.title().to_owned().into();
        let name = RowName {
            id: id.clone(),
            title: title.clone(),
        };
        let is_set = standing.is_set;
        let this = self.this.clone();
        self.plain_row(name, about, None, move |_, _, cx| {
            let (this, place) = (this.clone(), place.clone());
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(state_of(&id, is_set, cx))
                .when(is_deletable, |row| {
                    row.child(forget_button(&id, &title, move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.delete_from_preferences(place.clone(), window, cx);
                        })
                        .ok();
                    }))
                })
                .into_any_element()
        })
    }

    pub(super) fn secret_row(
        &self,
        entry: &PluginEntry,
        setting: &PluginSetting,
        cx: &App,
    ) -> SettingItem {
        let place = (entry.id().to_owned(), setting.key().to_owned());
        let id = declared_setting(&place.0, &place.1);
        let title: SharedString = setting.title().to_owned().into();
        let standing = self.extensions.read(cx).secret(&place.0, &place.1);
        if let Some(file) = &standing.file {
            return self.secret_from_file(place, setting, file, &standing, cx);
        }
        let form = self.secrets.form.as_ref().filter(|it| it.place == place);
        let said = form
            .and_then(|form| form.refused.clone())
            .or(standing.problem.clone());
        let (not_used, is_deletable) = self.values_not_used(&place, cx);
        let kept = if standing.is_exposed {
            WHO_READS_IT
        } else {
            WHERE_IT_IS
        };
        let problems: Vec<String> = said.into_iter().chain(not_used).collect();
        let about = About {
            help: [about(setting, standing.is_set).as_str(), kept]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            problem: (!problems.is_empty()).then(|| problems.join("\n")),
        };
        let name = RowName {
            id: id.clone(),
            title: title.clone(),
        };
        let this = self.this.clone();
        let button = move |kind: &str| Button::new(element_id(kind, &id)).small();
        let Some(form) = form else {
            let is_set = standing.is_set;
            return self.plain_row(name, about, None, move |_, _, cx| {
                let act = |act: fn(&mut Self, Place, &mut Window, &mut Context<Self>)| {
                    let (this, place) = (this.clone(), place.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        this.update(cx, |this, cx| act(this, place.clone(), window, cx))
                            .ok();
                    }
                };
                let set = if is_set { "Replace" } else { "Set" };
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(state_of(&place_id(&place), is_set, cx))
                    .child(
                        button("proofread-secret-set")
                            .outline()
                            .label(format!("{set}…"))
                            .accessibility_label(format!("{set} {title}…"))
                            .disabled(standing.is_changing)
                            .on_click(act(Self::open_secret)),
                    )
                    .when(is_set, |row| {
                        row.child(
                            button("proofread-secret-remove")
                                .ghost()
                                .label("Remove")
                                .accessibility_label(format!("Remove {title}"))
                                .disabled(standing.is_changing)
                                .on_click(act(|this, place, _, cx| this.remove_secret(place, cx))),
                        )
                    })
                    .when(is_deletable, |row| {
                        row.child(forget_button(
                            &place_id(&place),
                            &title,
                            act(Self::delete_from_preferences),
                        ))
                    })
                    .into_any_element()
            });
        };
        let (field, is_sent) = (form.field.clone(), form.is_sent);
        let lines = form.pasted.as_ref().map(|text| text.trim().lines().count());
        self.plain_row(name, about, None, move |_, _, cx| {
            let act = |act: fn(&mut Self, &Place, &mut Context<Self>)| {
                let (this, place) = (this.clone(), place.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| act(this, &place, cx)).ok();
                }
            };
            let (paste, pasted_at) = (this.clone(), place.clone());
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .capture_action(move |_: &Paste, _, cx| {
                    let taken = paste.update(cx, |this, cx| this.paste_secret(&pasted_at, cx));
                    if taken.unwrap_or_default() {
                        cx.stop_propagation();
                    }
                })
                .map(|row| match lines {
                    Some(lines) => row.child(
                        div()
                            .id(element_id("proofread-secret-pasted", &place_id(&place)))
                            .role(Role::Status)
                            .test_support()
                            .aria_label(format!("Pasted, {lines} lines"))
                            .text_size(SMALL)
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Pasted, {lines} lines")),
                    ),
                    None => row.child(
                        Input::new(&field)
                            .id(element_id("proofread-setting", &place_id(&place)))
                            .small()
                            .w(FIELD_WIDTH)
                            .max_w_full()
                            .aria_label(title.clone()),
                    ),
                })
                // The keyboard goes from the field, or from what was pasted,
                // to Save.
                .child(
                    button("proofread-secret-save")
                        .primary()
                        .label("Save")
                        .accessibility_label(format!("Save {title}"))
                        .disabled(is_sent)
                        .on_click(act(Self::save_secret)),
                )
                .child(
                    button("proofread-secret-cancel")
                        .ghost()
                        .label("Cancel")
                        .disabled(is_sent)
                        .on_click(act(Self::close_secret)),
                )
                .into_any_element()
        })
    }
}

fn state_of(id: &str, is_set: bool, cx: &App) -> impl IntoElement {
    let state = if is_set { "Set" } else { "Not set" };
    div()
        .id(element_id("proofread-secret-state", id))
        .role(Role::Status)
        .test_support()
        .aria_label(state)
        .map(|shown| {
            if is_set {
                shown.child(Tag::secondary().small().child(state))
            } else {
                shown
                    .text_size(SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(state)
            }
        })
}

fn forget_button(
    id: &str,
    title: &str,
    forget: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(element_id("proofread-secret-forget", id))
        .small()
        .ghost()
        .label(format!("Delete it from {PREFERENCES_FILE}"))
        .accessibility_label(format!("Delete {title} from {PREFERENCES_FILE}"))
        .on_click(forget)
}

fn place_id((id, key): &Place) -> SharedString {
    declared_setting(id, key)
}
