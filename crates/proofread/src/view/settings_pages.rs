use gpui_kit::component::button::{Toggle, ToggleGroup, ToggleVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings, SettingsState,
};
use gpui_kit::component::switch::Switch;
use gpui_kit::{Axis, ElementId, Focusable as _, SharedString};
use proofread_coverage::CoverageMode;
use proofread_extensions::HandoffFormat;
use proofread_keys::key_text;
use proofread_preferences::{
    CHECK_PULL_REQUESTS, CODE_FONT, CODE_SIZE, CODE_SIZES, COVERAGE, FINISH_ON, FinishOn,
    HANDOFF_FOLDER, HANDOFF_FORMAT, INTERFACE_SIZE, Keeping, Key, Standing, THEME, Theme,
    UNCHANGED_LINES, UnchangedLines, WRAP_LINES,
};
use proofread_theme::{CodeFont, SMALL, at_base};
use proofread_ui_reader::chosen;

use super::finish_handoff::existing_folder;
use super::*;
use crate::MarkReviewedAndNext;
use crate::preferences::Zoom;

/// Every setting: its id, the name of its row, and the name it has in the
/// palette, where no page or group stands above it.
pub(super) const SETTINGS: [(&str, &str, &str); 11] = [
    ("theme", "Theme", "theme"),
    ("interface-size", "Interface size", "interface size"),
    ("code-font", "Code font", "code font"),
    ("code-size", "Code size", "code size"),
    ("wrap-lines", "Wrap long lines", "wrap long lines"),
    ("coverage", "Mark files Reviewed", "mark files Reviewed"),
    (
        "unchanged-lines",
        "Unchanged lines around a change",
        "unchanged lines around a change",
    ),
    (
        "check-pull-requests",
        "Check an open pull request for new commits",
        "check an open pull request for new commits",
    ),
    ("finish-on", "Start on", "where Finish review starts"),
    ("handoff-format", "Format", "handoff format"),
    (
        "handoff-folder",
        "Save handoffs to",
        "folder for saved handoffs",
    ),
];

const LIST_WIDTH: Rems = at_base(184.);

const NARROW_LIST_WIDTH: Rems = at_base(144.);

/// Under this a page stands its controls below their names.
const ROW_WIDTH: Rems = at_base(480.);

const FOLDER_WIDTH: Rems = at_base(220.);

const CHOOSER_UNAVAILABLE: &str = "Choosing a folder needs your desktop's file chooser, and it \
     could not be opened here. Type the folder instead.";

type Fonts = SelectState<SearchableVec<SharedString>>;

pub(super) struct SettingsPages {
    this: gpui_kit::WeakEntity<Self>,
    preferences: Entity<AppPreferences>,
    extensions: Entity<ExtensionHost>,
    state: Entity<SettingsState>,
    fonts: Entity<Fonts>,
    folder: Entity<InputState>,
    /// The folder the field was last given, to tell a change elsewhere from
    /// what is being typed.
    folder_set: String,
    folder_is_missing: bool,
    chooser_failed: bool,
    /// Whether a page is too narrow for a control beside its name.
    is_stacked: bool,
    folder_look: Option<Task<()>>,
    _fonts_read: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsPages {
    pub(super) fn new(
        preferences: Entity<AppPreferences>,
        extensions: Entity<ExtensionHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let font: SharedString = preferences.read(cx).get(&CODE_FONT).into();
        let fonts = cx.new(|cx| {
            let only = SearchableVec::new(vec![font]);
            Fonts::new(only, Some(Default::default()), window, cx).searchable(true)
        });
        let text = cx.text_system().clone();
        let read = cx.background_spawn(async move { proofread_theme::fixed_width_fonts(&text) });
        let fonts_read = cx.spawn_in(window, async move |this, cx| {
            let installed = read.await;
            this.update_in(cx, |this, window, cx| {
                this.offer_fonts(installed, window, cx)
            })
            .ok();
        });
        let folder_set = preferences.read(cx).get(&HANDOFF_FOLDER);
        let folder = cx.new(|cx| InputState::new(window, cx).default_value(folder_set.clone()));
        let subscriptions = vec![
            cx.observe_in(&preferences, window, |this, _, window, cx| {
                this.follow_preferences(window, cx);
            }),
            cx.observe(&extensions, |_, _, cx| cx.notify()),
            cx.subscribe(&fonts, |this, _, event, cx| {
                let SelectEvent::Confirm(chosen) = event;
                if let Some(font) = chosen {
                    this.set(&CODE_FONT, &font.to_string(), cx);
                }
            }),
            cx.subscribe(&folder, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.keep_typed(cx);
                }
            }),
        ];
        let mut this = Self {
            this: cx.weak_entity(),
            preferences,
            extensions,
            state: cx.new(|cx| SettingsState::new(window, cx)),
            fonts,
            folder,
            folder_set,
            folder_is_missing: false,
            chooser_failed: false,
            is_stacked: false,
            folder_look: None,
            _fonts_read: fonts_read,
            _subscriptions: subscriptions,
        };
        this.look_for_folder(cx);
        this
    }

    pub(super) fn show(
        &mut self,
        at: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = at {
            self.state
                .update(cx, |state, cx| state.reveal_item(row_id(id), cx));
        }
        self.state.focus_handle(cx).focus(window, cx);
    }

    /// Text counts once it is entered or the field is left.
    pub(super) fn keep_typed(&mut self, cx: &mut Context<Self>) {
        let typed = self.folder.read(cx).value().trim().to_owned();
        if typed == self.folder_set {
            return;
        }
        if typed.is_empty() {
            self.preferences
                .update(cx, |preferences, cx| preferences.reset(&HANDOFF_FOLDER, cx));
        } else {
            self.set(&HANDOFF_FOLDER, &typed, cx);
        }
    }

    fn set<T>(&self, key: &Key<T>, value: &T, cx: &mut Context<Self>) {
        self.preferences
            .update(cx, |preferences, cx| preferences.set(key, value, cx));
    }

    /// The fields that hold text of their own show a change made elsewhere.
    fn follow_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let font: SharedString = self.preferences.read(cx).get(&CODE_FONT).into();
        if self.fonts.read(cx).selected_value() != Some(&font) {
            self.fonts
                .update(cx, |fonts, cx| fonts.set_selected_value(&font, window, cx));
        }
        let folder = self.preferences.read(cx).get(&HANDOFF_FOLDER);
        let typed = self.folder.read(cx).value().trim().to_owned();
        if folder != self.folder_set || typed.is_empty() {
            self.folder_set = folder.clone();
            self.chooser_failed = false;
            if typed != folder {
                self.folder
                    .update(cx, |field, cx| field.set_value(folder, window, cx));
            }
            self.look_for_folder(cx);
        }
        cx.notify();
    }

    fn offer_fonts(
        &mut self,
        mut installed: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen: SharedString = self.preferences.read(cx).get(&CODE_FONT).into();
        if !installed.contains(&chosen) {
            installed.insert(0, chosen.clone());
        }
        self.fonts.update(cx, |fonts, cx| {
            fonts.set_items(SearchableVec::new(installed), window, cx);
            fonts.set_selected_value(&chosen, window, cx);
        });
        cx.notify();
    }

    /// Off the interface's thread: the folder can be on a disk that is slow to
    /// answer.
    fn look_for_folder(&mut self, cx: &mut Context<Self>) {
        let folder = self.folder_set.clone();
        self.folder_look = Some(cx.spawn(async move |this, cx| {
            let missing = cx
                .background_spawn(async move { existing_folder(&folder).is_none() })
                .await;
            this.update(cx, |this, cx| {
                this.folder_is_missing = missing;
                cx.notify();
            })
            .ok();
        }));
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(chosen) = chosen.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let folder = match chosen {
                    Ok(paths) => paths.and_then(|paths| paths.into_iter().next()),
                    Err(_) => {
                        this.chooser_failed = true;
                        None
                    }
                };
                if let Some(folder) = folder.as_deref().and_then(|folder| folder.to_str()) {
                    this.set(&HANDOFF_FOLDER, &folder.to_owned(), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn row<T: PartialEq + 'static>(
        &self,
        id: &'static str,
        key: &'static Key<T>,
        about: impl Into<String>,
        words: impl Fn(&T) -> String,
        control: impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static,
        cx: &App,
    ) -> SettingItem {
        let title = title_of(id);
        let preferences = self.preferences.read(cx);
        let standing = preferences.layers().standing(key);
        let note = standing_note(&standing, preferences.layers().managed_by(), words);
        let about = [Some(about.into()), note]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let undo = standing.changed.then(|| {
            if standing.keeping == Keeping::Saved {
                "Reset"
            } else {
                "Undo"
            }
        });
        let preferences = self.preferences.clone();
        let described = about.clone();
        let field = SettingField::render(move |options, window, cx| {
            let stacked = options.layout() == Axis::Vertical;
            let reset = undo.map(|undo| {
                let preferences = preferences.clone();
                Button::new(element_id("proofread-setting-reset", id))
                    .ghost()
                    .small()
                    .icon(IconName::Undo2)
                    .label(undo)
                    .accessibility_label(format!("{undo}: {title}"))
                    .text_color(cx.theme().muted_foreground)
                    .on_click(move |_, _, cx| {
                        preferences.update(cx, |preferences, cx| preferences.reset(key, cx));
                    })
            });
            div()
                .id(element_id("proofread-setting-field", id))
                .role(Role::Group)
                .test_support()
                .aria_label(title)
                .aria_description(described.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                // Read from the left where the control stands under its name,
                // so the control keeps its place when the button comes and goes.
                .when(!stacked, |field| field.justify_end().flex_row_reverse())
                .child(control(stacked, window, cx))
                .children(reset)
        });
        let layout = if self.is_stacked {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let item = SettingItem::new(title, field).id(row_id(id)).layout(layout);
        if about.is_empty() {
            item
        } else {
            item.description(about)
        }
    }
}

impl SettingsPages {
    fn page(&self, title: &'static str, icon: IconName) -> SettingPage {
        let page = SettingPage::new(title).resettable(false);
        // The narrow list has room for the names alone.
        if self.is_stacked {
            page
        } else {
            page.icon(icon)
        }
    }

    fn appearance(&self, cx: &App) -> SettingPage {
        let preferences = self.preferences.read(cx);
        let theme = preferences.get(&THEME);
        let wrap = preferences.get(&WRAP_LINES);
        let code_size = preferences.get(&CODE_SIZE);
        let font_note = font_note(&proofread_theme::code_font(cx));
        let keys = |action: &dyn gpui_kit::Action| key_text(action, cx).unwrap_or_default();
        let remembered = format!(
            "Unified or split, and one scroll or one file at a time, stay as you last left them. \
             Change them while reading with {} and {}.",
            keys(&proofread_ui_reader::SwitchDiffLayout),
            keys(&proofread_ui_reader::SwitchFilesView),
        );
        let handle = self.preferences.clone();
        let themes = self.row(
            "theme",
            &THEME,
            "System follows your desktop, and changes with it.",
            |theme| theme_words(*theme).to_owned(),
            move |_, _, cx| {
                let preferences = handle.clone();
                let options = THEMES.into_iter().map(|option| {
                    chosen::option(
                        Toggle::new(theme_words(option)).label(theme_words(option)),
                        option == theme,
                        cx.theme(),
                    )
                });
                ToggleGroup::new("proofread-setting-theme")
                    .segmented()
                    .single()
                    .outline()
                    .small()
                    .accessibility_label("Theme")
                    .children(options.collect::<Vec<_>>())
                    .on_click(move |checks, _, cx| {
                        if let Some(option) = chosen::pressed(checks).and_then(|at| THEMES.get(at))
                        {
                            preferences.update(cx, |preferences, cx| {
                                preferences.set(&THEME, option, cx);
                            });
                        }
                    })
                    .into_any_element()
            },
            cx,
        );
        let handle = self.preferences.clone();
        let interface = self.row(
            "interface-size",
            &INTERFACE_SIZE,
            "Scales everything, the code included.",
            percent,
            move |_, _, cx| {
                let zoom = |zoom: Zoom| {
                    let preferences = handle.clone();
                    move |cx: &mut App| {
                        preferences.update(cx, |preferences, cx| preferences.zoom(zoom, cx));
                    }
                };
                stepper(
                    "interface-size",
                    "interface size",
                    percent(&proofread_theme::zoom(cx)),
                    proofread_theme::smaller_zoom(cx).map(|_| zoom(Zoom::Out)),
                    proofread_theme::larger_zoom(cx).map(|_| zoom(Zoom::In)),
                    cx,
                )
            },
            cx,
        );
        let fonts = self.fonts.clone();
        let code_font = self.row(
            "code-font",
            &CODE_FONT,
            font_note,
            Clone::clone,
            move |stacked, _, _| {
                div()
                    .when(stacked, |field| field.w_full())
                    .when(!stacked, |field| field.w(FOLDER_WIDTH))
                    .child(
                        Select::new(&fonts)
                            .id("proofread-setting-code-font")
                            .small()
                            .accessibility_label("Code font")
                            .search_placeholder("Find a font"),
                    )
                    .into_any_element()
            },
            cx,
        );
        let handle = self.preferences.clone();
        let code_sizes = self.row(
            "code-size",
            &CODE_SIZE,
            "Compared with the interface.",
            percent,
            move |_, _, cx| {
                let choose = |size: u16| {
                    let preferences = handle.clone();
                    move |cx: &mut App| {
                        preferences.update(cx, |preferences, cx| {
                            preferences.set(&CODE_SIZE, &size, cx);
                        });
                    }
                };
                let smaller = CODE_SIZES.into_iter().rev().find(|size| *size < code_size);
                let larger = CODE_SIZES.into_iter().find(|size| *size > code_size);
                stepper(
                    "code-size",
                    "code size",
                    percent(&code_size),
                    smaller.map(choose),
                    larger.map(choose),
                    cx,
                )
            },
            cx,
        );
        let wrapping = self.row(
            "wrap-lines",
            &WRAP_LINES,
            "Off scrolls a long line sideways.",
            on_or_off,
            self.switch("wrap-lines", &WRAP_LINES, wrap),
            cx,
        );
        self.page("Appearance", IconName::Palette)
            .group(
                SettingGroup::new()
                    .title("Interface")
                    .items([themes, interface]),
            )
            .group(
                SettingGroup::new()
                    .title("Code")
                    .items([code_font, code_sizes, wrapping])
                    .footer(move |_, cx| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(code_preview(cx))
                            .child(foot(remembered.clone()))
                    }),
            )
    }

    fn reviewing(&self, cx: &App) -> SettingPage {
        let preferences = self.preferences.read(cx);
        let coverage = preferences.get(&COVERAGE);
        let lines = preferences.get(&UNCHANGED_LINES);
        let checks = preferences.get(&CHECK_PULL_REQUESTS);
        let handle = self.preferences.clone();
        let marking = self
            .row(
                "coverage",
                &COVERAGE,
                "",
                |mode| coverage_words(*mode).to_owned(),
                move |_, _, cx| coverage_choice(coverage, handle.clone(), cx),
                cx,
            )
            .layout(Axis::Vertical)
            .keywords(
                COVERAGE_MODES
                    .map(|mode| format!("{} {}", coverage_words(mode), coverage_about(mode, cx))),
            );
        let context = self
            .row(
                "unchanged-lines",
                &UNCHANGED_LINES,
                "",
                |lines| lines_words(*lines).to_owned(),
                self.choice(
                    "unchanged-lines",
                    &UNCHANGED_LINES,
                    lines_words(lines).into(),
                    UnchangedLines::ALL
                        .into_iter()
                        .map(|option| (lines_words(option).into(), option, option == lines))
                        .collect(),
                ),
                cx,
            )
            .keywords(["context"]);
        let updates = self
            .row(
                "check-pull-requests",
                &CHECK_PULL_REQUESTS,
                "Once a minute. Nothing moves until you update the review.",
                on_or_off,
                self.switch("check-pull-requests", &CHECK_PULL_REQUESTS, checks),
                cx,
            )
            .keywords(["update"]);
        self.page("Reviewing", IconName::ListChecks)
            .group(SettingGroup::new().title("Reviewed marks").item(marking))
            .group(SettingGroup::new().title("Changes").item(context))
            .group(SettingGroup::new().title("Updates").item(updates))
    }

    fn finishing(&self, cx: &App) -> SettingPage {
        let preferences = self.preferences.read(cx);
        let start = preferences.get(&FINISH_ON);
        let saved = preferences.get(&HANDOFF_FORMAT);
        let formats = self.extensions.read(cx).handoff_formats();
        let starting = self.row(
            "finish-on",
            &FINISH_ON,
            "A review with no pull request always starts on Agent handoff.",
            |start| start_words(*start).to_owned(),
            self.choice(
                "finish-on",
                &FINISH_ON,
                start_words(start).into(),
                [FinishOn::GitHub, FinishOn::Handoff]
                    .into_iter()
                    .map(|option| (start_words(option).into(), option, option == start))
                    .collect(),
            ),
            cx,
        );
        let extensions = self.extensions.read(cx);
        let offered = Formats::new(&formats, saved.as_deref());
        let format = self.row(
            "handoff-format",
            &HANDOFF_FORMAT,
            offered.about(|plugin| extensions.plugin_name(plugin)),
            |id| match id {
                Some(id) => format_words(&formats, id),
                None => "The first format".to_owned(),
            },
            self.choice(
                "handoff-format",
                &HANDOFF_FORMAT,
                offered.label(),
                offered.options(),
            ),
            cx,
        );
        let folder_note = if self.chooser_failed {
            CHOOSER_UNAVAILABLE.to_owned()
        } else if self.folder_is_missing {
            format!(
                "There is no folder {}. Saving starts in your home folder until there is.",
                self.folder_set
            )
        } else {
            "Where the file chooser opens.".to_owned()
        };
        let this = self.this.clone();
        let field = self.folder.clone();
        let folder = self.row(
            "handoff-folder",
            &HANDOFF_FOLDER,
            folder_note,
            Clone::clone,
            move |stacked, _, _| {
                let pages = this.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .when(stacked, |row| row.w_full())
                    .child(
                        Input::new(&field)
                            .id("proofread-setting-handoff-folder")
                            .small()
                            .w(FOLDER_WIDTH)
                            .max_w_full()
                            .aria_label("Save handoffs to"),
                    )
                    .child(
                        Button::new("proofread-setting-handoff-folder-choose")
                            .small()
                            .outline()
                            .label("Choose folder…")
                            .on_click(move |_, window, cx| {
                                pages
                                    .update(cx, |pages, cx| pages.choose_folder(window, cx))
                                    .ok();
                            }),
                    )
                    .into_any_element()
            },
            cx,
        );
        self.page("Finishing", IconName::Send)
            .group(SettingGroup::new().title("Finish review").item(starting))
            .group(
                SettingGroup::new()
                    .title("Agent handoff")
                    .items([format, folder])
                    .footer(|_, _| {
                        foot(
                            "A finished review is always confirmed before it is sent. That is \
                             not a setting."
                                .to_owned(),
                        )
                    }),
            )
    }

    fn switch(
        &self,
        id: &'static str,
        key: &'static Key<bool>,
        is_on: bool,
    ) -> impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static {
        let preferences = self.preferences.clone();
        move |_, _, _| {
            let preferences = preferences.clone();
            Switch::new(element_id("proofread-setting", id))
                .checked(is_on)
                .accessibility_label(title_of(id))
                .on_change(move |is_on, _, cx| {
                    preferences.update(cx, |preferences, cx| preferences.set(key, is_on, cx));
                })
                .into_any_element()
        }
    }

    fn choice<T: Clone + 'static>(
        &self,
        id: &'static str,
        key: &'static Key<T>,
        shown: SharedString,
        options: Vec<(SharedString, T, bool)>,
    ) -> impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static {
        let preferences = self.preferences.clone();
        move |_, _, _| {
            let preferences = preferences.clone();
            let options = options.clone();
            Button::new(element_id("proofread-setting", id))
                .small()
                .outline()
                .dropdown_caret(true)
                .label(shown.clone())
                .accessibility_label(format!("{}: {shown}", title_of(id)))
                .disabled(options.is_empty())
                .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, _| {
                    options
                        .iter()
                        .fold(menu, |menu, (label, value, is_chosen)| {
                            let preferences = preferences.clone();
                            let value = value.clone();
                            menu.item(
                                PopupMenuItem::new(label.clone())
                                    .checked(*is_chosen)
                                    .on_click(move |_, _, cx| {
                                        preferences.update(cx, |preferences, cx| {
                                            preferences.set(key, &value, cx);
                                        });
                                    }),
                            )
                        })
                })
                .into_any_element()
        }
    }

    fn problems(&self, cx: &App) -> Vec<String> {
        let preferences = self.preferences.read(cx);
        let mut problems: Vec<String> = preferences
            .save_problem()
            .map(|problem| format!("{problem}. The change was undone."))
            .into_iter()
            .collect();
        problems.extend(
            preferences
                .layers()
                .problems()
                .map(|problem| format!("{problem}. Correct the file for its settings to count.")),
        );
        problems
    }
}

impl Render for SettingsPages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        let room = window
            .viewport_size()
            .width
            .min(super::settings::WIDTH.to_pixels(rem));
        self.is_stacked = room < (LIST_WIDTH + ROW_WIDTH).to_pixels(rem);
        let list = if self.is_stacked {
            NARROW_LIST_WIDTH
        } else {
            LIST_WIDTH
        };
        let problems = self.problems(cx);
        let theme = cx.theme();
        div()
            .id("proofread-settings-pages")
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .when(!problems.is_empty(), |pages| {
                let words = problems.join("\n");
                pages.child(
                    div()
                        .id("proofread-settings-problem")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(words.clone())
                        .flex_shrink_0()
                        .px(proofread_theme::INSET)
                        .py_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(SMALL)
                        .text_color(theme.danger)
                        .child(words),
                )
            })
            .child(
                div().flex_1().min_h_0().child(
                    Settings::new("proofread-settings")
                        .state(&self.state)
                        .small()
                        .sidebar_width(list.to_pixels(rem))
                        .sidebar_size_range(
                            NARROW_LIST_WIDTH.to_pixels(rem)..at_base(260.).to_pixels(rem),
                        )
                        .page(self.appearance(cx))
                        .page(self.reviewing(cx))
                        .page(self.finishing(cx)),
                ),
            )
    }
}

fn element_id(prefix: &str, id: &str) -> ElementId {
    ElementId::Name(format!("{prefix}/{id}").into())
}

fn row_id(id: &str) -> ElementId {
    element_id("proofread-setting-row", id)
}

fn title_of(id: &str) -> &'static str {
    SETTINGS
        .iter()
        .find(|(setting, _, _)| *setting == id)
        .map(|(_, title, _)| *title)
        .unwrap_or_default()
}

/// Says when a change does not last, and who decided the value it stands over.
fn standing_note<T>(
    standing: &Standing<T>,
    managed_by: Option<&str>,
    words: impl Fn(&T) -> String,
) -> Option<String> {
    let lasts = if standing.changed {
        "Your change lasts until restart."
    } else {
        "A change here lasts until restart."
    };
    let source = match standing.keeping {
        Keeping::Saved => return None,
        Keeping::Managed => managed_by.unwrap_or("managed.json"),
        Keeping::ReadOnly { declared: true } => "preferences.json",
        Keeping::ReadOnly { declared: false } => {
            return Some(format!("preferences.json is read-only. {lasts}"));
        }
        Keeping::Nowhere => return Some(format!("There is no settings folder. {lasts}")),
    };
    Some(if standing.changed {
        format!("{} in {source}. {lasts}", words(&standing.declared))
    } else if standing.keeping == Keeping::Managed && managed_by.is_some() {
        format!("Set by {source}. {lasts}")
    } else {
        format!("Set in {source}. {lasts}")
    })
}

fn font_note(font: &CodeFont) -> String {
    if font.used == font.chosen {
        String::new()
    } else {
        format!(
            "{} is not installed, so {} is used.",
            font.chosen, font.used
        )
    }
}

fn foot(text: String) -> AnyElement {
    div().text_size(SMALL).child(text).into_any_element()
}

fn code_preview(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let lines = [
        "/// Waits longer after every failure.",
        "fn delay(attempt: u32) -> Duration {",
        "    BASE * 2_u32.pow(attempt.min(6))",
        "}",
    ];
    div()
        .id("proofread-settings-code-preview")
        .role(Role::Label)
        .test_support()
        .aria_label(format!("Code in {}", theme.mono_font_family))
        .overflow_hidden()
        .px(proofread_theme::INSET)
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .font_family(theme.mono_font_family.clone())
        .text_size(rems(theme.mono_font_size.as_f32() / 16.))
        .text_color(theme.foreground)
        .children(lines.map(|line| div().whitespace_nowrap().child(line)))
        .into_any_element()
}

fn stepper<S: Fn(&mut App) + 'static>(
    id: &'static str,
    name: &'static str,
    value: String,
    smaller: Option<S>,
    larger: Option<S>,
    cx: &App,
) -> AnyElement {
    let step = |way: &'static str, icon: IconName, step: Option<S>| {
        Button::new(element_id("proofread-setting", &format!("{id}/{way}")))
            .ghost()
            .small()
            .icon(icon)
            .accessibility_label(format!("{way} {name}"))
            .disabled(step.is_none())
            .when_some(step, |button, step| {
                button.on_click(move |_, _, cx| step(cx))
            })
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .border_1()
        .border_color(cx.theme().input)
        .rounded(cx.theme().radius)
        .child(step("Decrease", IconName::Minus, smaller))
        .child(
            div()
                .id(element_id("proofread-setting-value", id))
                .role(Role::Status)
                .test_support()
                .aria_label(value.clone())
                .min_w(at_base(44.))
                .text_center()
                .text_size(SMALL)
                .child(value),
        )
        .child(step("Increase", IconName::Plus, larger))
        .into_any_element()
}

const THEMES: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

fn theme_words(theme: Theme) -> &'static str {
    match theme {
        Theme::System => "System",
        Theme::Light => "Light",
        Theme::Dark => "Dark",
    }
}

fn percent(size: &u16) -> String {
    format!("{size}%")
}

fn on_or_off(is_on: &bool) -> String {
    if *is_on { "On" } else { "Off" }.to_owned()
}

fn lines_words(lines: UnchangedLines) -> &'static str {
    match lines {
        UnchangedLines::Three => "3 lines",
        UnchangedLines::Ten => "10 lines",
        UnchangedLines::TwentyFive => "25 lines",
        UnchangedLines::WholeFile => "Whole file",
    }
}

fn start_words(start: FinishOn) -> &'static str {
    match start {
        FinishOn::GitHub => "GitHub review",
        FinishOn::Handoff => "Agent handoff",
    }
}

const COVERAGE_MODES: [CoverageMode; 3] = [
    CoverageMode::Manual,
    CoverageMode::Automatic,
    CoverageMode::Off,
];

fn coverage_words(mode: CoverageMode) -> &'static str {
    match mode {
        CoverageMode::Automatic => "Also when read",
        CoverageMode::Off => "Off",
        _ => "By hand",
    }
}

fn coverage_about(mode: CoverageMode, cx: &App) -> String {
    match mode {
        CoverageMode::Automatic => "A file is marked once you scroll past its end.".to_owned(),
        CoverageMode::Off => "No marks or totals. Marks you have are kept.".to_owned(),
        _ => match key_text(&MarkReviewedAndNext, cx) {
            Some(key) => format!("Only {key} or the checkbox marks a file."),
            None => "Only the checkbox marks a file.".to_owned(),
        },
    }
}

fn coverage_choice(
    running: CoverageMode,
    preferences: Entity<AppPreferences>,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    RadioGroup::new("proofread-setting-coverage")
        .selected_index(COVERAGE_MODES.iter().position(|mode| *mode == running))
        .children(COVERAGE_MODES.map(|mode| {
            let (words, about) = (coverage_words(mode), coverage_about(mode, cx));
            Radio::new(element_id("proofread-setting-coverage", mode.token()))
                .small()
                .accessibility_label(words)
                .aria_description(about.clone())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .line_height(gpui_kit::relative(1.4))
                        .child(words)
                        .child(div().text_size(SMALL).text_color(muted).child(about)),
                )
        }))
        .on_change(move |index, _, cx| {
            if let Some(mode) = COVERAGE_MODES.get(*index) {
                preferences.update(cx, |preferences, cx| preferences.set(&COVERAGE, mode, cx));
            }
        })
        .into_any_element()
}

fn format_words(formats: &[HandoffFormat], id: &str) -> String {
    formats
        .iter()
        .find(|format| format.id() == id)
        .map_or_else(|| id.to_owned(), |format| format.title().to_owned())
}

/// The formats the loaded plugins offer, and the saved one even when its
/// plugin is off or gone.
struct Formats<'a> {
    offered: &'a [HandoffFormat],
    used: Option<&'a HandoffFormat>,
    missing: Option<&'a str>,
}

impl<'a> Formats<'a> {
    fn new(offered: &'a [HandoffFormat], saved: Option<&'a str>) -> Self {
        let found = saved.and_then(|id| offered.iter().find(|format| format.id() == id));
        Self {
            offered,
            used: found.or_else(|| offered.first()),
            missing: saved.filter(|_| found.is_none()),
        }
    }

    fn label(&self) -> SharedString {
        match (self.missing, self.used) {
            (Some(id), _) => format!("{id} (unavailable)").into(),
            (None, Some(format)) => format.title().to_owned().into(),
            (None, None) => "None".into(),
        }
    }

    fn about(&self, name_of: impl Fn(&str) -> String) -> String {
        match (self.missing, self.used) {
            (Some(_), Some(format)) => format!(
                "The plugin of this format is off or missing, so {} is used.",
                format.title()
            ),
            (Some(_), None) => "The plugin of this format is off or missing.".to_owned(),
            (None, Some(format)) => format!("From the plugin {}.", name_of(format.plugin())),
            (None, None) => "No plugin that is on offers a format.".to_owned(),
        }
    }

    fn options(&self) -> Vec<(SharedString, Option<String>, bool)> {
        let missing = self
            .missing
            .map(|id| (self.label(), Some(id.to_owned()), true));
        missing
            .into_iter()
            .chain(self.offered.iter().map(|format| {
                let is_used = self.missing.is_none()
                    && self.used.is_some_and(|used| used.id() == format.id());
                (
                    format.title().to_owned().into(),
                    Some(format.id().to_owned()),
                    is_used,
                )
            }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_code_font_is_named_with_the_one_used_instead() {
        let font = |chosen: &'static str, used: &'static str| CodeFont {
            chosen: chosen.into(),
            used: used.into(),
        };
        assert_eq!(font_note(&font("Fira Code", "Fira Code")), "");
        assert_eq!(
            font_note(&font("Fira Code", "Noto Sans Mono")),
            "Fira Code is not installed, so Noto Sans Mono is used."
        );
    }

    #[test]
    fn a_value_that_is_not_the_reviewers_to_keep_says_so() {
        let note = |keeping, changed, by| {
            standing_note(
                &Standing {
                    keeping,
                    declared: true,
                    changed,
                },
                by,
                on_or_off,
            )
        };
        assert_eq!(note(Keeping::Saved, true, None), None);
        for (keeping, changed, by, said) in [
            (Keeping::Managed, false, Some("NixOS"), "Set by NixOS."),
            (Keeping::Managed, true, Some("NixOS"), "On in NixOS."),
            (Keeping::Managed, false, None, "Set in managed.json."),
            (Keeping::Managed, true, None, "On in managed.json."),
            (
                Keeping::ReadOnly { declared: true },
                true,
                None,
                "On in preferences.json.",
            ),
            (
                Keeping::ReadOnly { declared: false },
                false,
                None,
                "preferences.json is read-only.",
            ),
            (
                Keeping::Nowhere,
                false,
                None,
                "There is no settings folder.",
            ),
        ] {
            let lasts = if changed {
                "Your change lasts until restart."
            } else {
                "A change here lasts until restart."
            };
            assert_eq!(
                note(keeping, changed, by).as_deref(),
                Some(format!("{said} {lasts}").as_str())
            );
        }
    }
}
