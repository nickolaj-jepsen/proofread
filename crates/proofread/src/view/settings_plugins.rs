use gpui_kit::base::ElementExt as _;
use gpui_kit::component::Icon;
use gpui_kit::component::setting::{SelectIndex, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::{Div, SharedString, WeakEntity};
use proofread_extensions::{
    ExtensionHost, ForgeCapability, PluginApproval, PluginEntry, PluginOrigin, PluginStatus,
    PluginTerms,
};
use proofread_preferences::{Keeping, plugin_on};
use proofread_theme::{BODY, SMALL};

use super::plugin_switch::{PluginAsk, PluginQuestion};
use super::settings_accounts::{account_setting, answers, sentence};
use super::settings_declared::plugin_and_key;
use super::settings_pages::{
    MANAGED_FILE, PREFERENCES_FILE, SettingsPages, done_by, foot, heading, row_id, standing_note,
    under_heading,
};
use super::*;

/// The setting the palette and the commands name when they mean no plugin.
pub(super) const PLUGINS: &str = "plugins";

const PREFIX: &str = "plugin/";

/// The pages that always stand before the one of the first plugin: Appearance,
/// Reviewing, Finishing, Accounts, All plugins.
const PAGES_BEFORE: usize = 5;

const NO_CODE_HAS_RUN: &str = "None of its code has run.";

const UNTIL_RESTART: &str = "until Proofread restarts";

const RUNS_ON: &str = "It runs until you turn it off or close Proofread.";

const TRUST: &str = "Plugins are not sandboxed. Approving one trusts its code with the review data \
    it is given. The list above is what it asks the runtime for, not a limit on what it can do, \
    and turning it off cannot take back what it already sent. Every plugin can also read a few \
    variables of your session, such as your home folder and language. Approval covers its later \
    updates too.";

pub(super) fn plugin_setting(id: &str) -> SharedString {
    format!("{PREFIX}{id}").into()
}

/// The row at the end of the plugin's page.
fn end_setting(id: &str) -> SharedString {
    format!("plugin-end/{id}").into()
}

/// Why something could not be done to a plugin.
struct Problem {
    of: String,
    words: String,
    at_the_end: bool,
}

#[derive(Default)]
pub(super) struct Plugins {
    /// The plugins in the order of their pages, which the Kit knows only by
    /// their place.
    order: Vec<String>,
    question: Option<PluginQuestion>,
    problem: Option<Problem>,
    /// Whether the question or the problem is still to be brought into view.
    is_unseen: bool,
    /// The plugin whose folder is looked at before its removal is asked about.
    looking: Option<String>,
    /// What looking again found.
    found: Option<String>,
    folder_problem: Option<String>,
}

/// One plugin as both its page and its row in the list tell of it.
struct Shown {
    id: String,
    name: String,
    version: String,
    origin: PluginOrigin,
    path: String,
    is_on: bool,
    status: PluginStatus,
    approval: PluginApproval,
    /// What it asks for beyond what was approved.
    new_requests: Vec<String>,
    /// None while it is not loaded.
    provides: Option<Vec<String>>,
    /// None when they could not be read.
    requests: Option<Vec<String>>,
    failure: Option<String>,
    running_version: Option<String>,
    is_changed: bool,
    is_missing: bool,
    broken: Option<String>,
    has_never_run: bool,
    terms: Option<PluginTerms>,
    is_removing: bool,
    not_kept: Option<String>,
    standing: Option<String>,
    /// The tool that wrote `managed.json`, if it says.
    managed_by: Option<String>,
    waits: Option<Waits>,
    /// Why what `managed.json` says is not of this one.
    not_declared: Option<String>,
}

/// What `managed.json` says of a plugin since Proofread started. It counts from
/// the next start, or once a person applies it.
#[derive(Clone)]
pub(super) struct Waits {
    pub(super) title: String,
    pub(super) about: String,
    for_what: WaitsFor,
}

impl Waits {
    /// It says what the files make of the switch, and what runs instead.
    fn is_of_the_switch(&self) -> bool {
        matches!(self.for_what, WaitsFor::Start | WaitsFor::Stop)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitsFor {
    Start,
    Stop,
    Reload,
}

impl Shown {
    fn is_bundled(&self) -> bool {
        self.origin == PluginOrigin::Bundled
    }

    /// It was installed and approved in `managed.json`.
    fn is_declared(&self) -> bool {
        self.approval == PluginApproval::Declared
    }

    fn is_waiting(&self) -> bool {
        matches!(self.approval, PluginApproval::Waiting { .. })
    }

    fn is_loaded(&self) -> bool {
        self.status == PluginStatus::Loaded
    }

    /// There is something in its folder to load.
    fn is_whole(&self) -> bool {
        self.requests.is_some() && !self.is_missing && self.broken.is_none() && !self.is_removing
    }

    /// It was neither approved nor denied, and can be.
    fn asks(&self) -> bool {
        self.is_waiting() && self.is_on && self.is_whole()
    }

    /// It may run and does not, which nothing but a person changes now.
    fn is_not_loaded_yet(&self) -> bool {
        self.is_on
            && !self.is_waiting()
            && self.is_whole()
            && self.status == PluginStatus::NotLoaded
            && self.waits.is_none()
    }

    /// Whether the code of a plugin without an approval runs or ran, as far as
    /// is known.
    fn unapproved_words(&self) -> &'static str {
        if self.is_loaded() {
            RUNS_ON
        } else if self.has_never_run {
            NO_CODE_HAS_RUN
        } else {
            "It does not run."
        }
    }

    fn wants_attention(&self) -> bool {
        self.asks()
            || !self.new_requests.is_empty()
            || self.failure.is_some()
            || self.is_changed
            || self.is_missing
            || self.broken.is_some()
            || self.is_not_loaded_yet()
            || self.waits.is_some()
    }

    fn in_short(&self) -> String {
        if self.is_removing {
            return "Removing…".to_owned();
        }
        if self.requests.is_none() {
            return "What it asks for cannot be read. It cannot be loaded.".to_owned();
        }
        if self.is_missing {
            return format!("It is no longer in its folder. {RUNS_ON}");
        }
        if self.broken.is_some() {
            return format!("What is in its folder cannot be loaded. {RUNS_ON}");
        }
        if self.is_waiting() {
            let state = if self.is_on {
                "Waiting for your approval."
            } else {
                "Not approved."
            };
            return format!("{state} {}", self.unapproved_words());
        }
        if self.failure.is_some() {
            return "It could not be loaded.".to_owned();
        }
        if let Some(waits) = &self.waits {
            return waits.about.clone();
        }
        if self.is_not_loaded_yet() {
            return "Not loaded yet".to_owned();
        }
        if !self.is_loaded() {
            return "Off".to_owned();
        }
        if self.is_changed {
            return "It has changed since it was loaded.".to_owned();
        }
        match &self.approval {
            PluginApproval::Given { new, .. } if !new.is_empty() => {
                "It asks for more than you approved.".to_owned()
            }
            PluginApproval::Given { version, .. } => format!("Approved at {version}"),
            PluginApproval::Declared => format!("Version {}", self.version),
            _ => self
                .provides
                .as_ref()
                .filter(|provides| !provides.is_empty())
                .map_or_else(|| "On".to_owned(), |provides| provides.join(". ")),
        }
    }
}

/// Runs on the window, not within the pages: what it does comes back to them.
fn command(
    app: &WeakEntity<Proofread>,
    id: &str,
    run: impl Fn(&mut Proofread, &str, &mut Window, &mut Context<Proofread>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let (app, id) = (app.clone(), id.to_owned());
    move |_, window, cx| {
        app.update(cx, |app, cx| run(app, &id, window, cx)).ok();
    }
}

/// The button that does not wait for the next start.
pub(super) fn apply_now(
    app: &WeakEntity<Proofread>,
    id: &str,
    name: &str,
    waits: &Waits,
) -> Button {
    let for_what = waits.for_what;
    Button::new(element("apply", id))
        .small()
        .outline()
        .label("Apply now")
        .accessibility_label(format!("Apply now: {name}"))
        .on_click(command(
            app,
            id,
            move |app, id, window, cx| match for_what {
                WaitsFor::Start => app.turn_plugin_on(id, window, cx),
                WaitsFor::Stop => app.ask_about_plugin(id, PluginAsk::TurnOff, window, cx),
                WaitsFor::Reload => app.ask_about_plugin(id, PluginAsk::Reload, window, cx),
            },
        ))
}

fn element(kind: &str, id: &str) -> String {
    format!("proofread-plugin-{kind}/{id}")
}

impl SettingsPages {
    fn pages_before(&self) -> usize {
        PAGES_BEFORE + usize::from(self.has_managed_page)
    }

    /// Keeps the page that is shown when plugins come and go before it.
    pub(super) fn read_plugins(&mut self, cx: &mut Context<Self>) {
        let now: Vec<String> = {
            let host = self.extensions.read(cx);
            let of = |origin: PluginOrigin| {
                let entries = host.entries().iter();
                entries
                    .filter(move |entry| entry.origin() == origin)
                    .map(|entry| entry.id().to_owned())
            };
            of(PluginOrigin::Bundled)
                .chain(of(PluginOrigin::Manual))
                .collect()
        };
        if now == self.plugins.order {
            return;
        }
        let before = std::mem::replace(&mut self.plugins.order, now);
        let page = self.state.read(cx).selected_index().page_ix;
        let Some(shown) = page
            .checked_sub(self.pages_before())
            .and_then(|at| before.get(at))
        else {
            return;
        };
        let now = self.plugins.order.iter().position(|id| id == shown);
        let is_gone = now.is_none();
        let page_ix = now.unwrap_or_default() + self.pages_before() - usize::from(is_gone);
        if page_ix != page {
            let index = SelectIndex {
                page_ix,
                group_ix: None,
            };
            self.state
                .update(cx, |state, cx| state.set_selected_index(index, cx));
        }
        if is_gone {
            self.want(PLUGINS.into(), cx);
        }
    }

    /// What is named stands for all plugins once it is gone.
    pub(super) fn known_plugin(&self, at: SharedString) -> SharedString {
        if let Some((id, key)) = plugin_and_key(&at) {
            let is_known = self.declared.has(id, key);
            return if is_known {
                at
            } else {
                self.known_plugin(plugin_setting(id))
            };
        }
        let is_known = at
            .strip_prefix(PREFIX)
            .is_none_or(|id| self.plugins.order.iter().any(|known| known == id));
        if is_known { at } else { PLUGINS.into() }
    }

    pub(super) fn plugin_question(&self) -> Option<&PluginQuestion> {
        self.plugins.question.as_ref()
    }

    fn shows_plugin(&self, id: &str, cx: &App) -> bool {
        let page = self.state.read(cx).selected_index().page_ix;
        let shown = page.checked_sub(self.pages_before());
        shown.and_then(|at| self.plugins.order.get(at)) == Some(&id.to_owned())
    }

    /// Nothing but the question moves where the page is shown already.
    pub(super) fn ask_of_plugin(&mut self, question: PluginQuestion, cx: &mut Context<Self>) {
        let row = row_of(&question);
        if !self.shows_plugin(&question.id, cx) {
            self.show_row(plugin_setting(&question.id), cx);
        }
        self.plugins.problem = None;
        self.plugins.question = Some(question);
        self.plugins.is_unseen = true;
        self.want(row, cx);
    }

    pub(super) fn reword_plugin_question(
        &mut self,
        question: PluginQuestion,
        cx: &mut Context<Self>,
    ) {
        self.plugins.question = Some(question);
        cx.notify();
    }

    pub(super) fn forget_plugin_question(&mut self, cx: &mut Context<Self>) {
        self.plugins.problem = None;
        if let Some(asked) = self.plugins.question.take() {
            self.want(row_of(&asked), cx);
        }
        cx.notify();
    }

    pub(super) fn say_of_plugin(
        &mut self,
        id: &str,
        words: String,
        at_the_end: bool,
        cx: &mut Context<Self>,
    ) {
        self.plugins.problem = Some(Problem {
            of: id.to_owned(),
            words,
            at_the_end,
        });
        self.plugins.is_unseen = true;
        cx.notify();
    }

    pub(super) fn look_at_plugin_folder(&mut self, id: &str, cx: &mut Context<Self>) {
        self.plugins.problem = None;
        self.plugins.looking = Some(id.to_owned());
        cx.notify();
    }

    /// Whether what was found is still waited for: the person can have gone to
    /// another page.
    pub(super) fn looked_at_plugin_folder(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        cx.notify();
        let is_it = self.plugins.looking.take_if(|looking| looking == id);
        is_it.is_some() && self.shows_plugin(id, cx)
    }

    /// Brings what was just put on the page into view, once, and moves nothing
    /// that is in view.
    fn brought_into_view(&self) -> impl Fn(AnyElement) -> AnyElement + 'static {
        let pages = self.plugins.is_unseen.then(|| self.this.clone());
        move |shown| {
            let Some(pages) = pages.clone() else {
                return shown;
            };
            div()
                .child(shown)
                .on_prepaint(move |bounds, window, cx| {
                    window.request_autoscroll(bounds);
                    window.defer(cx, move |_, cx| {
                        pages
                            .update(cx, |pages, _| pages.plugins.is_unseen = false)
                            .ok();
                    });
                })
                .into_any_element()
        }
    }

    fn open_plugins_folder(&mut self, cx: &mut Context<Self>) {
        let folder = self.extensions.read(cx).plugin_dir().to_owned();
        self.plugins.folder_problem = match std::fs::create_dir_all(&folder) {
            Ok(()) => {
                cx.open_with_system(&folder);
                None
            }
            Err(error) => Some(format!("{} could not be made: {error}.", folder.display())),
        };
        cx.notify();
    }

    fn look_for_plugins(&mut self, cx: &mut Context<Self>) {
        self.plugins.problem = None;
        self.plugins.folder_problem = None;
        let before = Listed::of(self.extensions.read(cx));
        self.extensions.update(cx, |host, cx| host.look_again(cx));
        // For what managed.json says was installed. It is followed once it is read.
        self.preferences.update(cx, AppPreferences::reload);
        let now = Listed::of(self.extensions.read(cx));
        self.plugins.found = Some(now.since(&before));
        cx.notify();
    }

    /// What waits for the next start of Proofread, for the plugins that are
    /// declared or whose switch is or was.
    pub(super) fn waits(&self, entry: &PluginEntry, cx: &App) -> Option<Waits> {
        let host = self.extensions.read(cx);
        let preferences = self.preferences.read(cx);
        let (id, name) = (entry.id(), entry.name());
        let standing = preferences.layers().standing(&plugin_on(id));
        let by = preferences.layers().managed_by();
        let in_file = match standing.keeping {
            Keeping::Managed => by.unwrap_or(MANAGED_FILE),
            _ => PREFERENCES_FILE,
        };
        let is_on = preferences.get(&plugin_on(id));
        let is_declared = host.approval(id) == PluginApproval::Declared;
        let is_loaded = host.status(id) == PluginStatus::Loaded;
        let runs = preferences.plugin_runs(id);
        let (for_what, title, about) = if is_loaded && !is_on && runs {
            let about = format!("It runs {UNTIL_RESTART}.");
            (WaitsFor::Stop, format!("{name} is off in {in_file}"), about)
        } else if !is_loaded
            && is_on
            && host.may_run(id)
            && host.status(id) == PluginStatus::NotLoaded
            && (is_declared || standing.keeping == Keeping::Managed || !runs)
        {
            let title = if standing.keeping == Keeping::Managed {
                format!("{name} is on in {in_file}")
            } else if !runs {
                format!("{name} is not turned off any more")
            } else {
                format!("{name} was {}", done_by("installed", by))
            };
            let about = "It starts when Proofread restarts.".to_owned();
            (WaitsFor::Start, title, about)
        } else if is_loaded && is_declared && host.is_changed(id) {
            let running = host.running_version(id).unwrap_or_default();
            let about = if running == entry.version() {
                format!("What was loaded runs {UNTIL_RESTART}.")
            } else {
                format!(
                    "Version {} is installed. Version {running} runs {UNTIL_RESTART}.",
                    entry.version()
                )
            };
            (WaitsFor::Reload, format!("{name} has changed"), about)
        } else {
            return None;
        };
        Some(Waits {
            title,
            about,
            for_what,
        })
    }

    fn shown_plugin(&self, entry: &PluginEntry, cx: &App) -> Shown {
        let host = self.extensions.read(cx);
        let preferences = self.preferences.read(cx);
        let id = entry.id();
        let key = plugin_on(id);
        let status = host.status(id);
        let standing = preferences.layers().standing(&key);
        let is_on = preferences.get(&key);
        let words = |is_on: &bool| if *is_on { "On" } else { "Off" }.to_owned();
        let managed_by = preferences.layers().managed_by();
        let source = managed_by.unwrap_or(MANAGED_FILE);
        let approval = host.approval(id);
        let is_waiting = matches!(approval, PluginApproval::Waiting { .. });
        let not_declared = if is_waiting && host.runs_undeclared(id) {
            Some(format!(
                "It was {} and is not any more, so it needs your approval to run after a restart.",
                done_by("approved", managed_by)
            ))
        } else {
            host.declared_elsewhere(id).map(|folder| {
                let so = if is_waiting {
                    "so it asks"
                } else {
                    "and you approved it"
                };
                format!(
                    "{source} approved the plugin in {}. This one is another, {so}.",
                    folder.display()
                )
            })
        };
        Shown {
            id: id.to_owned(),
            name: entry.name().to_owned(),
            version: entry.version().to_owned(),
            origin: entry.origin(),
            path: entry.root().display().to_string(),
            is_on,
            status,
            new_requests: match &approval {
                PluginApproval::Given { new, .. } => {
                    new.iter().map(|request| entry.words_of(request)).collect()
                }
                _ => Vec::new(),
            },
            approval,
            provides: host.provides(id),
            requests: entry
                .requests()
                .map(|requests| requests.iter().map(|it| entry.words_of(it)).collect()),
            failure: host
                .failure_of(id)
                .map(|failure| failure.message().to_owned()),
            running_version: host.running_version(id).map(str::to_owned),
            is_changed: host.is_changed(id),
            is_missing: entry.is_missing(),
            broken: entry.broken().map(str::to_owned),
            has_never_run: host.has_never_run(id),
            terms: entry.terms(),
            is_removing: host.is_removing(id),
            not_kept: host.approval_not_kept(id).map(str::to_owned),
            standing: standing_note(&standing, managed_by, words),
            managed_by: managed_by.map(str::to_owned),
            waits: self.waits(entry, cx),
            not_declared,
        }
    }

    fn shown_plugins(&self, cx: &App) -> Vec<Shown> {
        let host = self.extensions.read(cx);
        let order = self.plugins.order.iter();
        order
            .filter_map(|id| host.entries().iter().find(|entry| entry.id() == id))
            .map(|entry| self.shown_plugin(entry, cx))
            .collect()
    }

    /// The Kit's list has no pages under pages, so they follow one another
    /// under a heading.
    pub(super) fn plugin_pages(&self, cx: &App) -> Vec<SettingPage> {
        let shown = self.shown_plugins(cx);
        let mut pages = vec![self.all_plugins(&shown, cx)];
        pages.extend(shown.into_iter().map(|plugin| self.plugin_page(plugin, cx)));
        pages
    }

    fn all_plugins(&self, shown: &[Shown], cx: &App) -> SettingPage {
        let host = self.extensions.read(cx);
        let this = self.this.clone();
        let buttons = move || {
            let (look, open) = (this.clone(), this.clone());
            line()
                .child(
                    Button::new("proofread-plugins-look-again")
                        .small()
                        .outline()
                        .label("Look again")
                        .tooltip("Finds plugins that are new, changed or gone. Runs none of them.")
                        .on_click(move |_, _, cx| {
                            look.update(cx, |this, cx| this.look_for_plugins(cx)).ok();
                        }),
                )
                .child(
                    Button::new("proofread-plugins-open-folder")
                        .small()
                        .outline()
                        .label("Open plugins folder")
                        .on_click(move |_, _, cx| {
                            open.update(cx, |this, cx| this.open_plugins_folder(cx))
                                .ok();
                        }),
                )
        };
        let mut alerts: Vec<(&'static str, String)> = Vec::new();
        if let Some(problem) = host.runtime_problem() {
            alerts.push((
                "proofread-plugins-runtime",
                format!("No plugin can run: {}", sentence(problem)),
            ));
        }
        if let Some(problem) = host.approvals_problem() {
            alerts.push((
                "proofread-plugins-approvals",
                format!(
                    "{} Until it can be read, none of your approvals counts, and one you give \
                     lasts until you close Proofread.",
                    sentence(problem)
                ),
            ));
        }
        if let Some(problem) = &self.plugins.folder_problem {
            alerts.push(("proofread-plugins-folder", problem.clone()));
        }
        let mut said = self.plugins.found.clone();
        if let Some(removed) = host.removed() {
            if removed.left.is_empty() {
                said = Some(format!("{} was removed.", removed.name));
            } else {
                let left = removed.left.join("\n");
                alerts.push((
                    "proofread-plugins-left",
                    format!("{} was turned off, but this is left:\n{left}", removed.name),
                ));
            }
        }
        let field = self.field(PLUGINS.into(), "Plugins".into(), String::new());
        let top = SettingItem::render(move |_, _, cx| {
            field(
                column()
                    .child(buttons())
                    .children(
                        alerts
                            .iter()
                            .map(|(id, words)| alert(*id, words.clone(), cx)),
                    )
                    .children(
                        said.clone()
                            .map(|words| status("proofread-plugins-said", words, cx)),
                    ),
            )
        })
        .id(row_id(PLUGINS))
        .keywords(["Plugins", "extensions", "Look again", "Open plugins folder"]);
        let mut items = vec![top];
        let waiting = shown.iter().filter(|plugin| plugin.asks());
        items.extend(waiting.map(|plugin| self.waiting_strip(plugin)));
        let rows = |is_bundled: bool, is_declared: bool| -> Vec<SettingItem> {
            shown
                .iter()
                // One that asks is told of above.
                .filter(|plugin| plugin.is_bundled() == is_bundled && !plugin.asks())
                .filter(|plugin| plugin.is_declared() == is_declared)
                .map(|plugin| self.plugin_row(plugin))
                .collect()
        };
        let bundled = rows(true, false);
        if !bundled.is_empty() {
            items.extend(section("Bundled with Proofread", bundled));
        }
        let declared = rows(false, true);
        let mut installed = rows(false, false);
        installed.extend(
            host.problems()
                .iter()
                .enumerate()
                .map(|(at, problem)| problem_row(at, problem.path(), problem.message())),
        );
        let is_any_waiting = shown.iter().any(Shown::asks);
        if installed.is_empty() && declared.is_empty() && !is_any_waiting {
            installed.push(
                SettingItem::render(|_, _, cx| {
                    status("proofread-plugins-none", "No plugins.".to_owned(), cx)
                })
                .keywords(["installed"]),
            );
        }
        let layers = self.preferences.read(cx).layers();
        let unless = if declared.is_empty() {
            String::new()
        } else {
            let source = layers.managed_by().unwrap_or(MANAGED_FILE);
            format!(", or when {source} installed it")
        };
        let folder = format!(
            "A plugin is a folder in {}. It runs only after you approve it{unless}, and stays \
             approved when it updates.",
            host.plugin_dir().display()
        );
        if !declared.is_empty() {
            items.extend(section(done_by("Installed", layers.managed_by()), declared));
        }
        if !installed.is_empty() {
            items.extend(section("Installed by you", installed));
        }
        let footer = move |_: &mut Window, _: &mut App| {
            div()
                .id("proofread-plugins-about")
                .role(Role::Label)
                .test_support()
                .aria_label(folder.clone())
                .pt_2()
                .child(foot(folder.clone()))
        };
        self.page("All plugins", IconName::Blocks)
            .group(whole_page(items).footer(footer))
    }

    fn waiting_strip(&self, plugin: &Shown) -> SettingItem {
        let (id, name) = (plugin.id.clone(), plugin.name.clone());
        let app = self.app.clone();
        let about = plugin.unapproved_words();
        SettingItem::render(move |_, _, cx| {
            let words = format!("{name} is waiting for your approval");
            strip(
                &element("waiting", &id),
                &words,
                about,
                Some(
                    Button::new(element("review", &id))
                        .small()
                        .outline()
                        .label("Review…")
                        .accessibility_label(format!("Review {name}"))
                        .on_click(open_page(&app, &id)),
                ),
                cx,
            )
        })
        .keywords([plugin.name.clone(), "approve, waiting".to_owned()])
    }

    fn plugin_row(&self, plugin: &Shown) -> SettingItem {
        let app = self.app.clone();
        let (id, name) = (plugin.id.clone(), plugin.name.clone());
        let about = plugin.in_short();
        let is_wrong = plugin.failure.is_some() || plugin.requests.is_none();
        let switch = plugin.is_bundled().then(|| self.switch_of(plugin));
        let label = format!("{name}. {about}");
        SettingItem::render(move |_, _, cx| {
            let theme = cx.theme();
            div()
                .id(element("row", &id))
                .role(Role::Group)
                .test_support()
                .aria_label(label.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1()
                .child(
                    div()
                        .flex_1()
                        .min_w(WORDS_WIDTH)
                        .text_size(BODY)
                        .child(div().font_medium().child(name.clone()))
                        .child(
                            div()
                                .text_size(SMALL)
                                .text_color(if is_wrong {
                                    theme.danger
                                } else {
                                    theme.muted_foreground
                                })
                                .child(about.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .children(switch.as_ref().map(|switch| switch("list")))
                        // Last, so that they stand under one another.
                        .child(
                            Button::new(element("open", &id))
                                .small()
                                .ghost()
                                .label("Open")
                                .accessibility_label(format!("Open {name}"))
                                .on_click(open_page(&app, &id)),
                        ),
                )
                .into_any_element()
        })
        .keywords([plugin.name.clone(), plugin.id.clone(), plugin.in_short()])
    }

    /// What runs counts as on, though its switch was turned off in a file.
    fn switch_of(&self, plugin: &Shown) -> impl Fn(&str) -> AnyElement + 'static {
        let is_on = plugin.is_on || plugin.is_loaded();
        let (app, id, name) = (self.app.clone(), plugin.id.clone(), plugin.name.clone());
        move |place| {
            let (app, id) = (app.clone(), id.clone());
            Switch::new(element(&format!("switch-{place}"), &id))
                .checked(is_on)
                .accessibility_label(name.clone())
                .on_change(move |is_on, window, cx| {
                    let is_on = *is_on;
                    app.update(cx, |app, cx| {
                        if is_on {
                            app.turn_plugin_on(&id, window, cx);
                        } else {
                            app.ask_about_plugin(&id, PluginAsk::TurnOff, window, cx);
                        }
                    })
                    .ok();
                })
                .into_any_element()
        }
    }

    fn plugin_page(&self, plugin: Shown, cx: &App) -> SettingPage {
        let wants_attention = plugin.wants_attention();
        let icon = if wants_attention {
            IconName::CircleAlert
        } else {
            IconName::Blocks
        };
        let mut items = vec![self.plugin_top(&plugin)];
        items.extend(self.plugin_account(&plugin, cx));
        let settings = self.declared_settings(&plugin.id, plugin.is_waiting(), cx);
        // What it asks for comes before it is trusted with anything.
        let (before, after) = if plugin.is_waiting() {
            (Vec::new(), settings)
        } else {
            (settings, Vec::new())
        };
        items.extend(before);
        let provides = match &plugin.provides {
            Some(provides) if provides.is_empty() => {
                vec!["Nothing besides what it draws itself.".to_owned()]
            }
            Some(provides) => provides.clone(),
            None => vec!["Only its code says, and it is not loaded.".to_owned()],
        };
        let requests = match &plugin.requests {
            Some(requests) if requests.is_empty() => vec!["Nothing.".to_owned()],
            Some(requests) => requests.clone(),
            None => vec![
                "What it asks for could not be read, so it cannot be approved or loaded."
                    .to_owned(),
            ],
        };
        items.extend(section(
            "Provides",
            vec![lines(&element("provides", &plugin.id), provides)],
        ));
        let mut asks = vec![lines(&element("requests", &plugin.id), requests)];
        if !plugin.is_bundled() {
            let id = element("trust", &plugin.id);
            asks.push(
                SettingItem::render(move |_, _, cx| status(id.clone(), TRUST.to_owned(), cx))
                    .keywords(["sandbox, trust"]),
            );
        }
        // What is part of Proofread asks nobody, unless for something.
        let asks_for_nothing = plugin.requests.as_ref().is_some_and(Vec::is_empty);
        if !(plugin.is_bundled() && asks_for_nothing) {
            items.extend(section("Asks for", asks));
        }
        items.extend(after);
        if !plugin.is_bundled() {
            items.extend(self.plugin_end(&plugin));
        }
        let mut page = self.page(plugin.name, icon);
        // The narrow list has room for no other mark.
        if wants_attention {
            page = page.icon(IconName::CircleAlert);
        }
        page.group(whole_page(items))
    }

    /// Its switch, or the way to approve it, and what has to be known now.
    fn plugin_top(&self, plugin: &Shown) -> SettingItem {
        let setting = plugin_setting(&plugin.id);
        let id = plugin.id.clone();
        let identity = if plugin.is_bundled() {
            format!("Bundled with Proofread · {}", plugin.version)
        } else {
            let installed = if plugin.is_declared() {
                done_by("Installed and approved", plugin.managed_by.as_deref())
            } else {
                "Installed by you".to_owned()
            };
            format!("{installed} · {} · {}", plugin.id, plugin.version)
        };
        let question = self.question_of(plugin, false);
        let into_view = self.brought_into_view();
        let has_switch = (!plugin.is_waiting() || plugin.is_loaded())
            && plugin.requests.is_some()
            && !plugin.is_removing;
        let switch = has_switch.then(|| self.switch_of(plugin));
        let mut alerts = Vec::new();
        if let Some(failure) = &plugin.failure {
            alerts.push((
                "failure",
                format!("It could not be loaded: {}", sentence(failure)),
            ));
        }
        let problem = self.problem_of(plugin, false);
        if let Some(why) = &plugin.not_kept {
            let what = if plugin.is_waiting() {
                "That you withdrew your approval is not saved, so it counts again at the next start."
            } else {
                "Your approval lasts until you close Proofread."
            };
            alerts.push(("not-kept", format!("{} {what}", sentence(why))));
        }
        let mut notes = Vec::new();
        if plugin.is_removing {
            notes.push("Removing…".to_owned());
        }
        if plugin.is_loaded() && !plugin.is_on && plugin.waits.is_none() {
            notes.push(
                "It was turned off in a file, and runs on because the review needs it.".to_owned(),
            );
        }
        if let Some(standing) = plugin.standing.clone()
            && has_switch
            && !plugin.waits.as_ref().is_some_and(Waits::is_of_the_switch)
        {
            notes.push(standing);
        }
        if let Some(not_declared) = plugin.not_declared.clone()
            && !plugin.is_waiting()
        {
            notes.push(not_declared);
        }
        let name = plugin.name.clone();
        let app = self.app.clone();
        let terms = plugin
            .terms
            .clone()
            .filter(|_| plugin.is_waiting() && plugin.is_whole());
        let can_deny = plugin.is_on && !plugin.is_loaded();
        let state = match (plugin.is_loaded(), plugin.is_on) {
            (true, _) => format!("{} is not approved any more.", plugin.name),
            (false, true) => format!("{} is waiting for your approval.", plugin.name),
            (false, false) => "Not approved.".to_owned(),
        };
        let state = format!("{state} {}", plugin.unapproved_words());
        let moved = match &plugin.approval {
            PluginApproval::Waiting {
                approved_at: Some(path),
            } => Some(format!(
                "You approved a plugin with this id in {}. This one is in another folder, so it \
                 asks again.",
                path.display()
            )),
            _ => None,
        };
        let moved = plugin.not_declared.clone().or(moved);
        // The question is what applying it asks.
        let waits = plugin.waits.clone().filter(|_| question.is_none());
        let failed = plugin.failure.is_some();
        let grew = (!plugin.new_requests.is_empty()).then(|| {
            let runs = if plugin.is_loaded() && !plugin.is_changed {
                " It is running with these."
            } else {
                ""
            };
            (
                format!("Version {} asks for more than you approved", plugin.version),
                format!("New: {}.{runs}", plugin.new_requests.join(", ")),
            )
        });
        let reload = (plugin.is_changed && waits.is_none()).then(|| {
            let running = plugin.running_version.as_deref().unwrap_or_default();
            if running == plugin.version {
                "Its files have changed since it was loaded. What runs is as it was.".to_owned()
            } else {
                format!(
                    "Version {} is in its folder. Version {running} runs.",
                    plugin.version
                )
            }
        });
        let is_not_loaded_yet = plugin.is_not_loaded_yet();
        let lost = if plugin.is_missing {
            Some((
                "missing",
                "It is no longer in its folder",
                RUNS_ON.to_owned(),
            ))
        } else {
            plugin.broken.as_ref().map(|why| {
                let why = sentence(why);
                let about = format!("It cannot be loaded again: {why} {RUNS_ON}");
                ("broken", "What is in its folder cannot be loaded", about)
            })
        };
        // The narrow list marks this page too faintly to be its only title.
        let title = self.is_stacked.then(|| plugin.name.clone());
        let field = self.field(
            setting.clone(),
            plugin.name.clone().into(),
            identity.clone(),
        );
        SettingItem::render(move |_, _, cx| {
            let act = |run: fn(&mut Proofread, &str, &mut Window, &mut Context<Proofread>)| {
                command(&app, &id, run)
            };
            let muted = cx.theme().muted_foreground;
            let top = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .id(element("identity", &id))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(identity.clone())
                        .min_w_0()
                        .text_size(SMALL)
                        .text_color(muted)
                        .child(identity.clone()),
                )
                .children(switch.as_ref().map(|switch| switch("page")));
            let approve = terms.clone().map(|terms| {
                let app = app.clone();
                let approve = command(&app, &id, move |app, id, window, cx| {
                    let ask = PluginAsk::Approve(terms.clone());
                    app.ask_about_plugin(id, ask, window, cx);
                });
                column()
                    .child(status(element("state", &id), state.clone(), cx))
                    .children(
                        moved
                            .clone()
                            .map(|words| status(element("moved", &id), words, cx)),
                    )
                    .child(
                        line()
                            .child(
                                Button::new(element("approve", &id))
                                    .small()
                                    .primary()
                                    .label("Approve and load")
                                    .accessibility_label(format!("Approve and load {name}"))
                                    .on_click(approve),
                            )
                            .when(can_deny, |line| {
                                line.child(
                                    Button::new(element("deny", &id))
                                        .small()
                                        .ghost()
                                        .label("Deny")
                                        .accessibility_label(format!("Deny {name}"))
                                        .on_click(act(|app, id, _, cx| app.deny_plugin(id, cx))),
                                )
                            }),
                    )
            });
            field(
                column()
                    .children(title.clone().map(|title| heading(title, cx)))
                    .child(top)
                    .children(
                        question
                            .as_ref()
                            .map(|question| into_view(ask(question, &app, cx))),
                    )
                    .children(
                        problem
                            .clone()
                            .map(|words| into_view(alert(element("problem", &id), words, cx))),
                    )
                    .children(
                        alerts
                            .iter()
                            .map(|(kind, words)| alert(element(kind, &id), words.clone(), cx)),
                    )
                    .when(failed, |body| {
                        body.child(
                            line().child(
                                Button::new(element("retry", &id))
                                    .small()
                                    .outline()
                                    .label("Try again")
                                    .accessibility_label(format!("Load {name} again"))
                                    .on_click(act(|app, id, window, cx| {
                                        app.load_plugin_again(id, window, cx);
                                    })),
                            ),
                        )
                    })
                    .when(is_not_loaded_yet, |body| {
                        body.child(strip(
                            &element("not-loaded", &id),
                            "Not loaded yet",
                            "It is on, and does nothing until it is loaded.",
                            Some(
                                Button::new(element("load", &id))
                                    .small()
                                    .outline()
                                    .label("Load")
                                    .accessibility_label(format!("Load {name}"))
                                    .on_click(act(|app, id, window, cx| {
                                        app.load_plugin_again(id, window, cx);
                                    })),
                            ),
                            cx,
                        ))
                    })
                    .children(approve)
                    .children(waits.as_ref().map(|waits| {
                        strip(
                            &element("waits", &id),
                            &waits.title,
                            &waits.about,
                            Some(apply_now(&app, &id, &name, waits)),
                            cx,
                        )
                    }))
                    .children(grew.as_ref().map(|(title, about)| {
                        strip(
                            &element("grew", &id),
                            title,
                            about,
                            Some(
                                Button::new(element("got-it", &id))
                                    .small()
                                    .outline()
                                    .label("Got it")
                                    .accessibility_label(format!("Got it: {title}"))
                                    .on_click(act(|app, id, _, cx| {
                                        app.extensions
                                            .update(cx, |host, cx| host.accept_requests(id, cx));
                                    })),
                            ),
                            cx,
                        )
                    }))
                    .children(reload.as_ref().map(|about| {
                        let title = format!("{name} has changed");
                        strip(
                            &element("changed", &id),
                            &title,
                            about,
                            Some(
                                Button::new(element("reload", &id))
                                    .small()
                                    .outline()
                                    .label("Reload")
                                    .accessibility_label(format!("Reload {name}"))
                                    .on_click(act(|app, id, window, cx| {
                                        app.ask_about_plugin(id, PluginAsk::Reload, window, cx);
                                    })),
                            ),
                            cx,
                        )
                    }))
                    .children(lost.as_ref().map(|(kind, title, about)| {
                        strip(&element(kind, &id), title, about, None, cx)
                    }))
                    .children(notes.iter().enumerate().map(|(at, words)| {
                        status(element(&format!("note-{at}"), &id), words.clone(), cx)
                    })),
            )
        })
        .id(row_id(&setting))
        .keywords([
            "Plugins".to_owned(),
            plugin.name.clone(),
            plugin.id.clone(),
            "on, off, approve, deny, reload, apply now".to_owned(),
        ])
    }

    fn question_of(&self, plugin: &Shown, at_the_end: bool) -> Option<PluginQuestion> {
        let asked = self.plugins.question.as_ref()?;
        (asked.id == plugin.id && asked.ask.is_at_the_end() == at_the_end).then(|| asked.clone())
    }

    fn problem_of(&self, plugin: &Shown, at_the_end: bool) -> Option<String> {
        let problem = self.plugins.problem.as_ref()?;
        (problem.of == plugin.id && problem.at_the_end == at_the_end).then(|| problem.words.clone())
    }

    fn plugin_account(&self, plugin: &Shown, cx: &App) -> Vec<SettingItem> {
        let host = self.extensions.read(cx);
        let providers = host.forge_providers();
        let its: Vec<SettingItem> = providers
            .iter()
            .filter(|provider| {
                provider.plugin() == plugin.id
                    && (provider.supports(ForgeCapability::Account)
                        || host.forge_account_origin(provider.id()).is_some())
            })
            .map(|provider| {
                let provider_id = provider.id().to_owned();
                let is_kept = host.forge_account_connected(&provider_id);
                let words = match host.forge_account_origin(&provider_id) {
                    Some(origin) if is_kept => format!("Connected for {origin}."),
                    _ => format!("No {} account is connected.", provider.title()),
                };
                let title = provider.title().to_owned();
                let app = self.app.clone();
                SettingItem::render(move |_, _, cx| {
                    let provider = provider_id.clone();
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(status(element("account", &provider), words.clone(), cx))
                        .child(
                            Button::new(element("open-account", &provider))
                                .small()
                                .outline()
                                .flex_shrink_0()
                                .label("Open account")
                                .accessibility_label(format!("Open the {title} account"))
                                .on_click(command(&app, &provider, |app, id, window, cx| {
                                    app.open_settings(Some(account_setting(id)), window, cx);
                                })),
                        )
                        .into_any_element()
                })
                .keywords(["Accounts", "sign in, access token"])
            })
            .collect();
        if its.is_empty() {
            its
        } else {
            section("Account", its)
        }
    }

    /// Where it came from, and the ways to be rid of it.
    fn plugin_end(&self, plugin: &Shown) -> Vec<SettingItem> {
        let app = self.app.clone();
        let (id, name) = (plugin.id.clone(), plugin.name.clone());
        let is_approved = matches!(plugin.approval, PluginApproval::Given { .. });
        let is_removable = !plugin.is_removing && !plugin.is_missing && !plugin.is_declared();
        let kept_there = plugin.is_declared().then(|| {
            let by = plugin.managed_by.as_deref();
            format!("{}, so it is removed there.", done_by("Installed", by))
        });
        let path = plugin.path.clone();
        let question = self.question_of(plugin, true);
        let problem = self.problem_of(plugin, true);
        let is_looking = self.plugins.looking.as_ref() == Some(&plugin.id);
        let into_view = self.brought_into_view();
        let field = self.field(end_setting(&plugin.id), "Where it is".into(), String::new());
        let row = SettingItem::render(move |_, _, cx| {
            let body = column().child(status(element("path", &id), path.clone(), cx));
            if let Some(question) = &question {
                return field(body.child(into_view(ask(question, &app, cx))));
            }
            let body = body
                .children(
                    kept_there
                        .clone()
                        .map(|words| status(element("kept-there", &id), words, cx)),
                )
                .child(
                    line()
                        .when(is_approved, |line| {
                            line.child(
                                Button::new(element("withdraw", &id))
                                    .small()
                                    .outline()
                                    .label("Withdraw approval")
                                    .accessibility_label(format!("Withdraw the approval of {name}"))
                                    .on_click(command(&app, &id, |app, id, window, cx| {
                                        app.ask_about_plugin(id, PluginAsk::Withdraw, window, cx);
                                    })),
                            )
                        })
                        .when(is_removable, |line| {
                            line.child(
                                Button::new(element("remove", &id))
                                    .small()
                                    .outline()
                                    .label("Remove plugin…")
                                    .accessibility_label(format!("Remove {name}…"))
                                    .on_click(command(&app, &id, |app, id, window, cx| {
                                        app.ask_to_remove_plugin(id, window, cx);
                                    })),
                            )
                        }),
                )
                .when(is_looking, |body| {
                    let words = "Looking at its folder…".to_owned();
                    body.child(status(element("looking", &id), words, cx))
                })
                .children(
                    problem
                        .clone()
                        .map(|words| into_view(alert(element("problem", &id), words, cx))),
                );
            field(body)
        })
        .keywords(["folder, remove, delete, uninstall, withdraw approval"]);
        section("Where it is", vec![row])
    }
}

/// The row with the buttons that ask this.
fn row_of(question: &PluginQuestion) -> SharedString {
    if question.ask.is_at_the_end() {
        end_setting(&question.id)
    } else {
        plugin_setting(&question.id)
    }
}

/// What the list of plugins holds, to tell what looking again brought.
#[derive(PartialEq)]
struct Listed {
    /// The name of each plugin, and whether it can be loaded anew.
    plugins: Vec<(String, String, bool)>,
    problems: Vec<String>,
}

impl Listed {
    fn of(host: &ExtensionHost) -> Self {
        let plugins = host.entries().iter().map(|entry| {
            let id = entry.id();
            let is_other = host.is_changed(id) || entry.is_missing() || entry.broken().is_some();
            (id.to_owned(), entry.name().to_owned(), is_other)
        });
        let problems = host.problems().iter();
        Self {
            plugins: plugins.collect(),
            problems: problems
                .map(|it| format!("{:?}{}", it.path(), it.message()))
                .collect(),
        }
    }

    fn since(&self, before: &Self) -> String {
        let names = |of: &Self, other: &Self| {
            let mut names = Vec::new();
            for (id, name, _) in &of.plugins {
                if !other.plugins.iter().any(|(known, _, _)| known == id) {
                    names.push(name.clone());
                }
            }
            names.join(", ")
        };
        let mut changed = Vec::new();
        for (id, name, is_other) in &self.plugins {
            let was_other = |(known, _, was): &(String, String, bool)| known == id && *was;
            if *is_other && !before.plugins.iter().any(was_other) {
                changed.push(name.clone());
            }
        }
        let mut said = Vec::new();
        for (words, names) in [
            ("Found", names(self, before)),
            ("Changed", changed.join(", ")),
            ("Gone", names(before, self)),
        ] {
            if !names.is_empty() {
                said.push(format!("{words}: {names}."));
            }
        }
        if said.is_empty() {
            return if self.problems == before.problems {
                "Nothing new was found.".to_owned()
            } else {
                "What cannot be loaded has changed.".to_owned()
            };
        }
        said.join(" ")
    }
}

fn open_page(
    app: &WeakEntity<Proofread>,
    id: &str,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    command(app, id, |app, id, window, cx| {
        app.open_settings(Some(plugin_setting(id)), window, cx);
    })
}

/// The Kit draws only the groups in view, and Tab cannot reach one that is not
/// drawn. A plugin's page is short enough to be one.
pub(super) fn whole_page(items: Vec<SettingItem>) -> SettingGroup {
    SettingGroup::new().items(items)
}

pub(super) fn section(title: impl Into<SharedString>, rows: Vec<SettingItem>) -> Vec<SettingItem> {
    under_heading(title, true, rows)
}

/// Narrower than this, what stands beside the words goes below them.
pub(super) const WORDS_WIDTH: gpui_kit::Rems = proofread_theme::at_base(130.);

pub(super) fn column() -> Div {
    div().flex().flex_col().gap_2()
}

fn line() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}

fn lines(id: &str, words: Vec<String>) -> SettingItem {
    let found_by = words.clone();
    let id = id.to_owned();
    SettingItem::render(move |_, _, _| {
        div()
            .id(id.clone())
            .role(Role::List)
            .test_support()
            .aria_label(words.join(", "))
            .flex()
            .flex_col()
            .gap_1()
            .text_size(BODY)
            .children(words.iter().enumerate().map(|(at, words)| {
                div()
                    .id(at)
                    .role(Role::ListItem)
                    .aria_label(words.clone())
                    .min_w_0()
                    .child(words.clone())
            }))
            .into_any_element()
    })
    .keywords(found_by)
}

pub(super) fn status(id: impl Into<SharedString>, words: String, cx: &App) -> AnyElement {
    div()
        .id(id.into())
        .role(Role::Status)
        .test_support()
        .aria_label(words.clone())
        .min_w_0()
        .text_size(SMALL)
        .text_color(cx.theme().muted_foreground)
        .child(words)
        .into_any_element()
}

pub(super) fn alert(id: impl Into<SharedString>, words: String, cx: &App) -> AnyElement {
    div()
        .id(id.into())
        .role(Role::Alert)
        .test_support()
        .aria_label(words.clone())
        .min_w_0()
        .text_size(SMALL)
        .text_color(cx.theme().danger)
        .child(words)
        .into_any_element()
}

/// Something to look at, with room for the button that settles it.
fn strip(id: &str, title: &str, about: &str, settle: Option<Button>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .id(id.to_owned())
        .role(Role::Status)
        .test_support()
        .aria_label(format!("{title}. {about}"))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .px(proofread_theme::INSET)
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .flex_1()
                .min_w(WORDS_WIDTH)
                .child(
                    Icon::new(IconName::CircleAlert)
                        .small()
                        .flex_shrink_0()
                        .text_color(theme.warning),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(BODY).font_medium().child(title.to_owned()))
                        .child(div().text_size(SMALL).child(about.to_owned())),
                ),
        )
        .children(settle)
        .into_any_element()
}

fn ask(question: &PluginQuestion, app: &WeakEntity<Proofread>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let label = [question.title.clone(), question.about.clone()]
        .into_iter()
        .chain(question.goes.iter().cloned())
        .chain(question.blocked.map(str::to_owned))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let cancel = Button::new("proofread-plugin-question-cancel")
        .small()
        .ghost()
        .label("Cancel")
        .on_click(command(app, &question.id, |app, _, _, cx| {
            app.forget_plugin_question(cx);
        }));
    let confirm = Button::new("proofread-plugin-question-confirm")
        .small()
        .label(question.yes)
        .accessibility_label(question.title.trim_end_matches('?').to_owned())
        .disabled(question.blocked.is_some())
        .on_click({
            let (app, question) = (app.clone(), question.clone());
            move |_, window, cx| {
                app.update(cx, |app, cx| {
                    app.answer_plugin_question(&question, window, cx);
                })
                .ok();
            }
        });
    let confirm = if question.ask.takes_away() {
        confirm.danger()
    } else {
        confirm.primary()
    };
    column()
        .id("proofread-plugin-question")
        .role(Role::Group)
        .test_support()
        .aria_label(label)
        .px(proofread_theme::INSET)
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .text_size(BODY)
        .child(div().font_medium().child(question.title.clone()))
        .when(!question.about.is_empty(), |body| {
            body.child(div().text_color(muted).child(question.about.clone()))
        })
        .when(!question.goes.is_empty(), |body| {
            body.child(
                div().flex().flex_col().gap_1().text_color(muted).children(
                    question
                        .goes
                        .iter()
                        .map(|thing| div().min_w_0().child(format!("• {thing}"))),
                ),
            )
        })
        .children(
            question
                .blocked
                .map(|why| alert("proofread-plugin-question-blocked", why.to_owned(), cx)),
        )
        .child(line().child(answers(cancel, confirm)))
        .into_any_element()
}

fn problem_row(at: usize, path: Option<&std::path::Path>, message: &str) -> SettingItem {
    let name = path
        .map(|path| match path.file_name() {
            Some(name) if name == "gpui-shell.json" => path.parent().unwrap_or(path),
            _ => path,
        })
        .and_then(|path| path.file_name())
        .map_or_else(
            || "A folder".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
    let about = format!("It cannot be loaded: {}", sentence(message));
    let keywords = [name.clone(), about.clone()];
    SettingItem::render(move |_, _, cx| {
        div()
            .id(element("folder-problem", &at.to_string()))
            .role(Role::Alert)
            .test_support()
            .aria_label(format!("{name}. {about}"))
            .text_size(BODY)
            .child(div().font_medium().child(name.clone()))
            .child(
                div()
                    .text_size(SMALL)
                    .text_color(cx.theme().danger)
                    .child(about.clone()),
            )
            .into_any_element()
    })
    .keywords(keywords)
}
