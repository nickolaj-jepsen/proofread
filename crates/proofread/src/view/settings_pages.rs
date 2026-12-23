use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Toggle, ToggleGroup, ToggleVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::setting::{
    SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage, SettingSection, Settings,
    SettingsState,
};
use gpui_kit::component::switch::Switch;
use gpui_kit::{Axis, Div, ElementId, Focusable as _, SharedString, Stateful, StyleRefinement};
use proofread_coverage::CoverageMode;
use proofread_extensions::HandoffFormat;
use proofread_keys::key_text;
use proofread_language::Language;
use proofread_preferences::{
    CHECK_PULL_REQUESTS, CODE_FONT, CODE_SIZE, CODE_SIZES, COVERAGE, FINISH_ON, FinishOn,
    GENERATED_FILES, HANDOFF_FOLDER, HANDOFF_FORMAT, INTERFACE_SIZE, Keeping, Key, Standing, THEME,
    Theme, UNCHANGED_LINES, UnchangedLines, WRAP_LINES,
};
use proofread_theme::{CodeFont, SMALL, at_base};
use proofread_ui_reader::chosen;

use super::settings_accounts::{ACCOUNTS, Accounts};
use super::settings_code::{self, CODE_NAVIGATION, Servers};
use super::settings_declared::{Declared, Field};
use super::settings_editor::{EDITOR_COMMAND_ROW, EDITOR_ROW, Editors};
use super::settings_files::{
    COPIES_ROW, DeviceFiles, FILES, PREFERENCES_ROW, REVIEWS_ROW, VERSION_ROW,
};
use super::settings_generated::{GENERATED_ROW, Patterns};
use super::settings_keyboard::{KEYBOARD, Shortcuts};
use super::settings_managed::{MANAGED, managed_page};
use super::settings_plugins::{Plugins, alert};
use super::settings_secrets::Secrets;
use super::*;
use crate::MarkReviewedAndNext;
use crate::code_approvals::{self, CodeApprovals};
use crate::notices::Notices;
use crate::preferences::Zoom;

/// Every setting: its id, the name of its row, and the name it has in the
/// palette, where no page or group stands above it.
pub(super) const SETTINGS: [(&str, &str, &str); 28] = [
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
    (GENERATED_ROW, "Generated files", "generated files"),
    (EDITOR_ROW, "Open files in", "editor to open files in"),
    (EDITOR_COMMAND_ROW, "Command", "command to open files with"),
    (
        "check-pull-requests",
        "Check an open pull request for new commits",
        "check an open pull request for new commits",
    ),
    (CODE_NAVIGATION, "Code navigation", "code navigation"),
    ("language-server-rust", "Rust", "language server for Rust"),
    (
        "language-server-typescript",
        "TypeScript and JavaScript",
        "language server for TypeScript and JavaScript",
    ),
    (
        "language-server-python",
        "Python",
        "language server for Python",
    ),
    ("language-server-go", "Go", "language server for Go"),
    ("finish-on", "Start on", "where Finish review starts"),
    ("handoff-format", "Format", "handoff format"),
    (
        "handoff-folder",
        "Save handoffs to",
        "folder for saved handoffs",
    ),
    (
        "notify-review-requests",
        "Someone asks for your review",
        "notify me of review requests",
    ),
    (
        "notify-pull-request",
        "New commits on the pull request you are reviewing",
        "notify me of new commits on a pull request",
    ),
    (
        "notify-branch",
        "New commits on the branch you are reviewing",
        "notify me of new commits on a branch",
    ),
    (
        "notify-runs",
        "A plugin run you started has finished",
        "notify me of finished plugin runs",
    ),
    (ACCOUNTS, "Accounts", "accounts and access tokens"),
    (PREFERENCES_ROW, "Preferences", "preferences file"),
    (
        REVIEWS_ROW,
        "Findings, marks and history",
        "folder of findings, marks and history",
    ),
    (
        COPIES_ROW,
        "Copies of uncommitted changes",
        "copies of uncommitted changes",
    ),
    (VERSION_ROW, "Version", "version and updates"),
];

pub(super) const MANAGED_FILE: &str = "managed.json";

pub(super) const PREFERENCES_FILE: &str = "preferences.json";

/// The pages that always stand first: Appearance, Reviewing, Code navigation,
/// Finishing, Notifications, Accounts, Keyboard, Files on this device.
pub(super) const FIRST_PAGES: usize = 8;

const LIST_WIDTH: Rems = at_base(184.);

const NARROW_LIST_WIDTH: Rems = at_base(112.);

/// Under this a page stands its controls below their names.
const ROW_WIDTH: Rems = at_base(600.);

pub(super) const FOLDER_WIDTH: Rems = at_base(220.);

/// The most a control or what is wrong with its value takes beside the name.
const BESIDE_WIDTH: Rems = at_base(250.);

/// The room a control surely has below the name, in the smallest window at the
/// largest size.
const BELOW_WIDTH: Rems = at_base(150.);

pub(super) const CHOOSER_UNAVAILABLE: &str = "Choosing a folder needs your desktop's file chooser, and it \
     could not be opened here. Type the folder instead.";

/// Draws the button that puts a changed setting back.
type Reset = Rc<dyn Fn(&App) -> AnyElement>;

type Fonts = SelectState<SearchableVec<SharedString>>;

/// What a row is known by and what it is called.
#[derive(Clone)]
pub(super) struct RowName {
    pub(super) id: SharedString,
    pub(super) title: SharedString,
}

impl From<&'static str> for RowName {
    fn from(id: &'static str) -> Self {
        Self {
            id: id.into(),
            title: title_of(id).into(),
        }
    }
}

/// What is said of the setting in a row.
#[derive(Default)]
pub(super) struct About {
    pub(super) help: String,
    /// What went wrong or does not count, said at its control.
    pub(super) problem: Option<String>,
}

impl From<String> for About {
    fn from(help: String) -> Self {
        Self {
            help,
            problem: None,
        }
    }
}

impl From<&str> for About {
    fn from(help: &str) -> Self {
        help.to_owned().into()
    }
}

pub(super) struct SettingsPages {
    pub(super) this: gpui_kit::WeakEntity<Self>,
    /// What a plugin's page does can close the review, which is the
    /// window's to do.
    pub(super) app: gpui_kit::WeakEntity<Proofread>,
    pub(super) preferences: Entity<AppPreferences>,
    pub(super) extensions: Entity<ExtensionHost>,
    pub(super) notices: Entity<Notices>,
    pub(super) accounts: Accounts,
    pub(super) plugins: Plugins,
    pub(super) declared: Declared,
    pub(super) secrets: Secrets,
    pub(super) shortcuts: Shortcuts,
    pub(super) editors: Editors,
    pub(super) servers: Servers,
    pub(super) code_approvals: Entity<CodeApprovals>,
    pub(super) files: DeviceFiles,
    pub(super) patterns: Patterns,
    /// Since the page of the notifications was last opened.
    pub(super) has_looked_for_service: bool,
    /// Whether the files have a page of their own, before those of the plugins.
    pub(super) has_managed_page: bool,
    pub(super) state: Entity<SettingsState>,
    fonts: Entity<Fonts>,
    /// Whether a page is too narrow for a control beside its name.
    pub(super) is_stacked: bool,
    /// The setting whose control gets the keyboard once it is drawn.
    wanted: Option<SharedString>,
    wanted_focus: FocusHandle,
    _fonts_read: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsPages {
    pub(super) fn new(
        app: gpui_kit::WeakEntity<Proofread>,
        preferences: Entity<AppPreferences>,
        extensions: Entity<ExtensionHost>,
        notices: Entity<Notices>,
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
        let code_approvals = code_approvals::of(cx);
        code_approvals.update(cx, CodeApprovals::reload);
        let subscriptions = vec![
            cx.observe(&code_approvals, |_, _, cx| cx.notify()),
            cx.observe_in(&preferences, window, |this, _, window, cx| {
                this.follow_preferences(window, cx);
            }),
            cx.observe_in(&extensions, window, |this, _, window, cx| {
                this.follow_accounts(window, cx);
                this.read_plugins(cx);
                this.read_declared(window, cx);
            }),
            cx.observe(&notices, |_, _, cx| cx.notify()),
            cx.subscribe(&fonts, |this, _, event, cx| {
                let SelectEvent::Confirm(chosen) = event;
                if let Some(font) = chosen {
                    this.set(&CODE_FONT, &font.to_string(), cx);
                }
            }),
            // A folder or an editor can have come or gone meanwhile.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.look_for_folders(cx);
                    this.look_for_editors(cx);
                    this.look_for_servers(cx);
                    this.code_approvals.update(cx, CodeApprovals::reload);
                    this.look_at_files_again(cx);
                    this.has_looked_for_service = false;
                }
            }),
        ];
        let has_managed_page = managed_page(preferences.read(cx).layers()).is_some();
        let patterns = preferences.read(cx).get(&GENERATED_FILES);
        let mut this = Self {
            has_managed_page,
            this: cx.weak_entity(),
            app,
            preferences,
            extensions,
            notices,
            accounts: Accounts::default(),
            plugins: Plugins::default(),
            declared: Declared::default(),
            secrets: Secrets::default(),
            shortcuts: Shortcuts::new(window, cx),
            editors: Editors::default(),
            servers: Servers::default(),
            code_approvals,
            files: DeviceFiles::default(),
            patterns: Patterns::new(&patterns, window, cx),
            has_looked_for_service: false,
            state: cx.new(|cx| SettingsState::new(window, cx)),
            fonts,
            is_stacked: false,
            wanted: None,
            wanted_focus: cx.focus_handle(),
            _fonts_read: fonts_read,
            _subscriptions: subscriptions,
        };
        this.read_accounts(window, cx);
        this.read_plugins(cx);
        this.read_declared(window, cx);
        this.look_for_editors(cx);
        this.look_for_servers(cx);
        this
    }

    pub(super) fn show(
        &mut self,
        at: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = match at {
            Some(at) if at == ACCOUNTS => self.first_account(cx).or(Some(at)),
            Some(at) if at == MANAGED && !self.has_managed_page => None,
            Some(at) if at == EDITOR_COMMAND_ROW && !self.takes_a_command(cx) => {
                Some(EDITOR_ROW.into())
            }
            at => at.map(|at| self.known_plugin(at)),
        };
        // Either is asked for as a whole, so no row of it is pointed at.
        let page = match at.as_deref() {
            Some(KEYBOARD) => Some(super::settings_keyboard::PAGE),
            Some(FILES) => Some(super::settings_files::PAGE),
            Some(CODE_NAVIGATION) => Some(settings_code::PAGE),
            _ => None,
        };
        self.state.update(cx, |state, cx| match (page, &at) {
            (Some(page_ix), _) => {
                state.set_query("", window, cx);
                let group_ix = None;
                state.set_selected_index(SelectIndex { page_ix, group_ix }, cx);
            }
            (None, Some(id)) => state.reveal_item(row_id(id), cx),
            (None, None) => {}
        });
        self.wanted = match at {
            Some(at) if at == CODE_NAVIGATION => {
                Some(settings_code::language_server_row(Language::Rust))
            }
            at => at,
        };
        self.state.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Brings this row into view, its page with it, and the keyboard to it.
    pub(super) fn show_row(&mut self, id: SharedString, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.reveal_item(row_id(&id), cx));
        self.want(id, cx);
    }

    /// The keyboard goes to the first control of this row once it is drawn.
    pub(super) fn want(&mut self, id: SharedString, cx: &mut Context<Self>) {
        self.wanted = Some(id);
        cx.notify();
    }

    /// From the row to the first control in it, or back to the search where
    /// none can be used.
    fn focus_wanted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.wanted.take().is_none() {
            return;
        }
        self.wanted_focus.focus(window, cx);
        window.focus_next(cx);
        if self.wanted_focus.is_focused(window) || !self.wanted_focus.contains_focused(window, cx) {
            self.state.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn set<T>(&self, key: &Key<T>, value: &T, cx: &mut Context<Self>) {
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
        self.follow_managed_page(cx);
        self.follow_editor(cx);
        self.follow_servers(cx);
        self.follow_declared(window, cx);
        self.follow_patterns(window, cx);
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

    /// `None` in the end when the chooser could not be opened.
    pub(super) fn choose_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<String>, &mut Context<Self>) + 'static,
    ) {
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
                match chosen {
                    Ok(paths) => {
                        let folder = paths.and_then(|paths| paths.into_iter().next());
                        if let Some(folder) = folder.as_deref().and_then(|folder| folder.to_str()) {
                            then(this, Some(folder.to_owned()), cx);
                        }
                    }
                    Err(_) => then(this, None, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// What is said of a value that is not simply saved, and the way back from
    /// a changed one.
    fn standing<T: PartialEq + 'static>(
        &self,
        name: &RowName,
        key: &Key<T>,
        words: impl Fn(&T) -> String,
        cx: &App,
    ) -> (Option<String>, Option<Reset>) {
        let RowName { id, title } = name.clone();
        let key = key.clone();
        let preferences = self.preferences.read(cx);
        let standing = preferences.layers().standing(&key);
        let note = standing_note(&standing, preferences.layers().managed_by(), words);
        let undo = if standing.keeping == Keeping::Saved {
            "Reset"
        } else {
            "Undo"
        };
        let preferences = self.preferences.clone();
        let reset = standing.changed.then(|| -> Reset {
            Rc::new(move |cx| {
                let (preferences, key) = (preferences.clone(), key.clone());
                Button::new(element_id("proofread-setting-reset", &id))
                    .ghost()
                    .small()
                    .icon(IconName::Undo2)
                    .label(undo)
                    .accessibility_label(format!("{undo}: {title}"))
                    .text_color(cx.theme().muted_foreground)
                    .on_click(move |_, _, cx| {
                        preferences.update(cx, |preferences, cx| preferences.reset(&key, cx));
                    })
                    .into_any_element()
            })
        });
        (note, reset)
    }

    /// What holds the control of a setting, for a reader of the screen and for
    /// the keyboard.
    pub(super) fn field(
        &self,
        id: SharedString,
        name: SharedString,
        about: String,
    ) -> impl Fn(Div) -> AnyElement + 'static {
        let wanted = self.if_wanted(&id);
        move |body| {
            let field = body
                .id(element_id("proofread-setting-field", &id))
                .role(Role::Group)
                .aria_label(name.clone())
                .when(!about.is_empty(), |field| {
                    field.aria_description(about.clone())
                });
            wanted(field).test_support().into_any_element()
        }
    }

    /// Hands the keyboard to what is drawn under this id, if it is for it.
    pub(super) fn if_wanted(
        &self,
        id: &SharedString,
    ) -> impl Fn(Stateful<Div>) -> Stateful<Div> + 'static + use<> {
        let wanted = (self.wanted.as_ref() == Some(id))
            .then(|| (self.this.clone(), self.wanted_focus.clone()));
        move |row| {
            row.when_some(wanted.clone(), |row, (pages, focus)| {
                row.track_focus(&focus).on_prepaint(move |_, window, cx| {
                    let pages = pages.clone();
                    // Its controls can be focused once the frame is drawn.
                    window.defer(cx, move |window, cx| {
                        pages
                            .update(cx, |pages, cx| pages.focus_wanted(window, cx))
                            .ok();
                    });
                })
            })
        }
    }

    pub(super) fn row<T: PartialEq + 'static>(
        &self,
        name: impl Into<RowName>,
        key: &Key<T>,
        about: impl Into<About>,
        words: impl Fn(&T) -> String,
        control: impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static,
        cx: &App,
    ) -> SettingItem {
        let name = name.into();
        let (note, reset) = self.standing(&name, key, words, cx);
        let mut about = about.into();
        if let Some(note) = note {
            if !about.help.is_empty() {
                about.help.push('\n');
            }
            about.help.push_str(&note);
        }
        self.plain_row(name, about, reset, control)
    }

    /// A row whose value is not one of the preferences.
    pub(super) fn plain_row(
        &self,
        name: RowName,
        about: impl Into<About>,
        reset: Option<Reset>,
        control: impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> SettingItem {
        let About { help, problem } = about.into();
        let field = self.field(name.id.clone(), name.title.clone(), help.clone());
        let said = problem.clone().map(|problem| {
            let id = format!("proofread-setting-problem/{}", name.id);
            (id, problem)
        });
        let field = SettingField::render(move |options, window, cx| {
            let stacked = options.layout() == Axis::Vertical;
            let controls = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                // Read from the left where the control stands under its
                // name, so the control keeps its place when the button
                // comes and goes.
                .when(!stacked, |field| field.justify_end().flex_row_reverse())
                .child(control(stacked, window, cx))
                .children(reset.as_ref().map(|reset| reset(cx)));
            let problem = said.clone().map(|(id, problem)| {
                div()
                    .when(!stacked, |said| said.max_w(BESIDE_WIDTH).text_right())
                    .child(alert(id, problem, cx))
            });
            field(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_w_full()
                    .when(stacked, |field| field.w_full())
                    .when(!stacked, |field| field.items_end())
                    .child(controls)
                    .children(problem),
            )
        });
        let layout = if self.is_stacked {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let item = SettingItem::new(name.title, field)
            .id(row_id(&name.id))
            .layout(layout);
        let item = item.keywords(problem);
        if help.is_empty() {
            item
        } else {
            item.description(help.clone()).keywords([help])
        }
    }

    /// The choices are read in full under their name, which is their heading.
    fn marking(&self, cx: &App) -> SettingItem {
        const ID: &str = "coverage";
        let running = self.preferences.read(cx).get(&COVERAGE);
        let words = |mode: &CoverageMode| coverage_words(*mode).to_owned();
        let (note, reset) = self.standing(&ID.into(), &COVERAGE, words, cx);
        let field = self.field(
            ID.into(),
            title_of(ID).into(),
            note.clone().unwrap_or_default(),
        );
        let preferences = self.preferences.clone();
        let keywords = std::iter::once(title_of(ID).to_owned())
            .chain(note.clone())
            .chain(
                COVERAGE_MODES
                    .map(|mode| format!("{} {}", coverage_words(mode), coverage_about(mode, cx))),
            );
        let item = SettingItem::render(move |_, _, cx| {
            let reset = reset.as_ref().map(|reset| reset(cx));
            let heading = heading_beside(title_of(ID), reset, cx);
            field(
                div()
                    .flex()
                    // The keyboard comes to the choices first, as in the rows.
                    .flex_col_reverse()
                    .gap_3()
                    .child(coverage_choice(running, preferences.clone(), cx))
                    .child(div().flex().flex_col().child(heading).when_some(
                        note.clone(),
                        |named, note| {
                            named.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(note),
                            )
                        },
                    )),
            )
        });
        item.id(row_id(ID)).keywords(keywords)
    }
}

impl SettingsPages {
    pub(super) fn page(&self, title: impl Into<SharedString>, icon: IconName) -> SettingPage {
        let page = SettingPage::new(title).resettable(false);
        // The narrow list has room for the names alone, and the one it marks
        // stands in for the title.
        if self.is_stacked {
            page.header_style(&StyleRefinement::default().hidden())
        } else {
            page.icon(icon).header_style(
                &StyleRefinement::default()
                    .font_semibold()
                    .text_size(proofread_theme::TITLE),
            )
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
            .group(headed("Interface", vec![themes, interface]))
            .group(
                headed("Code", vec![code_font, code_sizes, wrapping]).footer(move |_, cx| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(code_preview(wrap, cx))
                        .child(foot(remembered.clone()))
                }),
            )
    }

    fn reviewing(&self, cx: &App) -> SettingPage {
        let preferences = self.preferences.read(cx);
        let lines = preferences.get(&UNCHANGED_LINES);
        let checks = preferences.get(&CHECK_PULL_REQUESTS);
        let context = also(
            self.row(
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
            ),
            "context",
        );
        let updates = also(
            self.row(
                "check-pull-requests",
                &CHECK_PULL_REQUESTS,
                "Once a minute. Nothing moves until you update the review.",
                on_or_off,
                self.switch("check-pull-requests", &CHECK_PULL_REQUESTS, checks),
                cx,
            ),
            "update",
        );
        let mut opening = self.editor_rows(cx);
        opening.push(updates);
        self.page("Reviewing", IconName::ListChecks)
            .group(SettingGroup::new().item(self.marking(cx)))
            .group(headed("Changes", vec![context, self.patterns_row(cx)]))
            .group(headed("Opening and updating", opening))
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
            |id| format_choice_words(&formats, id.as_deref()),
            self.choice(
                "handoff-format",
                &HANDOFF_FORMAT,
                offered.label(),
                offered.options(),
            ),
            cx,
        );
        let folder = self.folder_row(
            Field::HandoffFolder,
            "handoff-folder".into(),
            &HANDOFF_FOLDER,
            "Where the file chooser opens.".to_owned(),
            Clone::clone,
            cx,
        );
        self.page("Finishing", IconName::Send)
            .group(headed("Finish review", vec![starting]))
            .group(
                headed("Agent handoff", vec![format, folder]).footer(|_, _| {
                    foot(
                        "A finished review is always confirmed before it is sent. That is \
                             not a setting."
                            .to_owned(),
                    )
                }),
            )
    }

    pub(super) fn switch(
        &self,
        name: impl Into<RowName>,
        key: &Key<bool>,
        is_on: bool,
    ) -> impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static {
        let preferences = self.preferences.clone();
        let (name, key) = (name.into(), key.clone());
        move |_, _, _| {
            let (preferences, key) = (preferences.clone(), key.clone());
            Switch::new(element_id("proofread-setting", &name.id))
                .checked(is_on)
                .accessibility_label(name.title.clone())
                .on_change(move |is_on, _, cx| {
                    preferences.update(cx, |preferences, cx| preferences.set(&key, is_on, cx));
                })
                .into_any_element()
        }
    }

    pub(super) fn choice<T: Clone + 'static>(
        &self,
        name: impl Into<RowName>,
        key: &Key<T>,
        shown: SharedString,
        options: Vec<(SharedString, T, bool)>,
    ) -> impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static {
        let preferences = self.preferences.clone();
        let (name, key) = (name.into(), key.clone());
        move |stacked, _, _| {
            let (preferences, key) = (preferences.clone(), key.clone());
            let options = options.clone();
            Button::new(element_id("proofread-setting", &name.id))
                .small()
                .outline()
                // A long name is cut short, and read in full in the menu.
                .min_w_0()
                .max_w(if stacked { BELOW_WIDTH } else { BESIDE_WIDTH })
                .dropdown_caret(true)
                .label(shown.clone())
                .accessibility_label(format!("{}: {shown}", name.title))
                .disabled(options.is_empty())
                .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, _| {
                    options
                        .iter()
                        .fold(menu, |menu, (label, value, is_chosen)| {
                            let (preferences, key) = (preferences.clone(), key.clone());
                            let value = value.clone();
                            menu.item(
                                PopupMenuItem::new(label.clone())
                                    .checked(*is_chosen)
                                    .on_click(move |_, _, cx| {
                                        preferences.update(cx, |preferences, cx| {
                                            preferences.set(&key, &value, cx);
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
        let layers = preferences.layers();
        problems.extend(layers.problems().map(|problem| {
            let is_in_use = layers.is_managed_known() && layers.managed_problem() == Some(problem);
            let then = if is_in_use {
                "Its last good values are in use."
            } else {
                "Correct the file for its settings to count."
            };
            format!("{problem}. {then}")
        }));
        problems
    }
}

impl Render for SettingsPages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        self.is_stacked =
            super::settings::width(window, cx) < (LIST_WIDTH + ROW_WIDTH).to_pixels(rem);
        let list = if self.is_stacked {
            NARROW_LIST_WIDTH
        } else {
            LIST_WIDTH
        };
        let problems = self.problems(cx);
        self.look_at_shown_files(cx);
        self.look_for_shown_service(cx);
        let mut settings = Settings::new("proofread-settings")
            .state(&self.state)
            .small()
            .sidebar_width(list.to_pixels(rem))
            .sidebar_size_range(NARROW_LIST_WIDTH.to_pixels(rem)..at_base(260.).to_pixels(rem))
            .page(self.appearance(cx))
            .page(self.reviewing(cx))
            .page(self.code_page(cx))
            .page(self.finishing(cx))
            .page(self.notifications(cx))
            .page(self.accounts_page(cx))
            .page(self.keyboard_page(cx))
            .page(self.files_page(cx));
        if let Some(managed) = self.managed(cx) {
            settings = settings.page(managed);
        }
        let settings =
            settings.section(SettingSection::new("Plugins").pages(self.plugin_pages(cx)));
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
            .child(div().flex_1().min_h_0().child(settings))
    }
}

pub(super) fn element_id(prefix: &str, id: &str) -> ElementId {
    ElementId::Name(format!("{prefix}/{id}").into())
}

pub(super) fn row_id(id: &str) -> ElementId {
    element_id("proofread-setting-row", id)
}

/// The Kit writes a group's own title small and muted, under its rows in rank.
pub(super) fn heading(title: impl Into<SharedString>, cx: &App) -> AnyElement {
    let title = title.into();
    div()
        .id(element_id("proofread-settings-heading", &title))
        .role(Role::Heading)
        .test_support()
        .aria_label(title.clone())
        .text_size(proofread_theme::BODY)
        .font_semibold()
        .text_color(cx.theme().foreground)
        .child(title)
        .into_any_element()
}

/// A heading with what acts on all that is under it.
pub(super) fn heading_beside(
    title: impl Into<SharedString>,
    button: Option<AnyElement>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .min_h(at_base(24.))
        .child(heading(title, cx))
        .children(button)
}

pub(super) fn headed(title: impl Into<SharedString>, rows: Vec<SettingItem>) -> SettingGroup {
    SettingGroup::new().items(under_heading(title, false, rows))
}

/// The heading is an item too, so it is found with whichever row is.
/// `is_further` sets it as far from the rows above it in its group as the Kit
/// sets one group from another.
pub(super) fn under_heading(
    title: impl Into<SharedString>,
    is_further: bool,
    rows: Vec<SettingItem>,
) -> Vec<SettingItem> {
    let title = title.into();
    let shown = move |cx: &App| heading(title.clone(), cx);
    under_drawn_heading(shown, is_further, rows)
}

pub(super) fn under_drawn_heading(
    heading: impl Fn(&App) -> AnyElement + 'static,
    is_further: bool,
    rows: Vec<SettingItem>,
) -> Vec<SettingItem> {
    let mut found_by = Vec::new();
    for row in &rows {
        if let SettingItem::Item { title, .. } = row {
            found_by.push(title.clone());
        }
        let (SettingItem::Item { keywords, .. } | SettingItem::Element { keywords, .. }) = row;
        found_by.extend(keywords.iter().cloned());
    }
    let heading = SettingItem::render(move |_, _, cx| {
        div()
            .when(is_further, |heading| heading.pt_4())
            .child(heading(cx))
            .into_any_element()
    })
    .keywords(found_by);
    std::iter::once(heading).chain(rows).collect()
}

/// Found by this word too.
pub(super) fn also(mut row: SettingItem, word: &'static str) -> SettingItem {
    if let SettingItem::Item { keywords, .. } = &mut row {
        keywords.push(word.into());
    }
    row
}

pub(super) fn title_of(id: &str) -> &'static str {
    SETTINGS
        .iter()
        .find(|(setting, _, _)| *setting == id)
        .map(|(_, title, _)| *title)
        .unwrap_or_default()
}

/// Who says what is in `managed.json`, as "Set by Home Manager".
pub(super) fn done_by(done: &str, managed_by: Option<&str>) -> String {
    match managed_by {
        Some(by) => format!("{done} by {by}"),
        None => format!("{done} in {MANAGED_FILE}"),
    }
}

/// Says when a change does not last, and who decided the value it stands over.
pub(super) fn standing_note<T>(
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
        Keeping::Managed => managed_by.unwrap_or(MANAGED_FILE),
        Keeping::ReadOnly { declared: true } => PREFERENCES_FILE,
        Keeping::ReadOnly { declared: false } => {
            return Some(format!("{PREFERENCES_FILE} is read-only. {lasts}"));
        }
        Keeping::Nowhere => return Some(format!("There is no settings folder. {lasts}")),
    };
    Some(if standing.changed {
        format!("{} in {source}. {lasts}", words(&standing.declared))
    } else if standing.keeping == Keeping::Managed {
        format!("{}. {lasts}", done_by("Set", managed_by))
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

pub(super) fn foot(text: String) -> AnyElement {
    div().pb_3().text_size(SMALL).child(text).into_any_element()
}

/// One line is too long, to show what becomes of those.
const SAMPLE_CODE: &str = "\
/// Waits longer after every failure, up to a limit, so that a service that is down is not asked again and again while it starts.
fn delay(attempt: u32) -> Duration {
    BASE * 2_u32.pow(attempt.min(6))
}";

fn code_preview(wrap: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let code = gpui_kit::StyledText::new(SAMPLE_CODE)
        .with_highlights(proofread_ui_reader::code_styles("rust", SAMPLE_CODE, theme));
    div()
        .id("proofread-settings-code-preview")
        .role(Role::Label)
        .test_support()
        .aria_label(format!("Code in {}", theme.mono_font_family))
        .w_full()
        .px(proofread_theme::INSET)
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .font_family(theme.mono_font_family.clone())
        .text_size(rems(theme.mono_font_size.as_f32() / 16.))
        .text_color(theme.foreground)
        .map(|sample| {
            if wrap {
                sample.child(code)
            } else {
                sample
                    .flex()
                    .overflow_x_scroll()
                    .child(div().flex_shrink_0().whitespace_nowrap().child(code))
            }
        })
        .into_any_element()
}

pub(super) fn stepper<S: Fn(&mut App) + 'static>(
    id: &str,
    name: &str,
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
        .bg(cx.theme().input_background())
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

pub(super) fn theme_words(theme: Theme) -> &'static str {
    match theme {
        Theme::System => "System",
        Theme::Light => "Light",
        Theme::Dark => "Dark",
    }
}

pub(super) fn percent(size: &u16) -> String {
    format!("{size}%")
}

pub(super) fn on_or_off(is_on: &bool) -> String {
    if *is_on { "On" } else { "Off" }.to_owned()
}

pub(super) fn lines_words(lines: UnchangedLines) -> &'static str {
    match lines {
        UnchangedLines::Three => "3 lines",
        UnchangedLines::Ten => "10 lines",
        UnchangedLines::TwentyFive => "25 lines",
        UnchangedLines::WholeFile => "Whole file",
    }
}

pub(super) fn start_words(start: FinishOn) -> &'static str {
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

pub(super) fn coverage_words(mode: CoverageMode) -> &'static str {
    match mode {
        CoverageMode::Automatic => "Also when read",
        CoverageMode::Off => "Off",
        _ => "By hand",
    }
}

fn coverage_about(mode: CoverageMode, cx: &App) -> String {
    match mode {
        CoverageMode::Automatic => {
            "A file is marked once you scroll past its end, unless hidden whitespace hides a \
             change in it."
                .to_owned()
        }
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

pub(super) fn format_choice_words(formats: &[HandoffFormat], id: Option<&str>) -> String {
    let Some(id) = id else {
        return "The first format".to_owned();
    };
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
