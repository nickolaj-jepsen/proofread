use gpui_kit::component::Icon;
use gpui_kit::component::setting::{SelectIndex, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::{Div, SharedString, WeakEntity};
use proofread_extensions::{
    ForgeCapability, PluginApproval, PluginEntry, PluginOrigin, PluginStatus, Request,
};
use proofread_preferences::plugin_on;
use proofread_theme::{BODY, SMALL};

use super::plugin_switch::{PluginAsk, PluginQuestion};
use super::settings_accounts::{account_setting, answers, sentence};
use super::settings_pages::{SettingsPages, foot, row_id, standing_note, under_heading};
use super::*;

/// The setting the palette and the commands name when they mean no plugin.
pub(super) const PLUGINS: &str = "plugins";

const PREFIX: &str = "plugin/";

/// The pages before the one of the first plugin: Appearance, Reviewing,
/// Finishing, Accounts, All plugins.
const PAGES_BEFORE: usize = 5;

const NO_CODE_HAS_RUN: &str = "None of its code has run.";

const TRUST: &str = "Plugins are not sandboxed. Approving one trusts its code with the review data \
    it is given. The list above is what it asks the runtime for, not a limit on what it can do, \
    and turning it off cannot take back what it already sent. Every plugin can also read a few \
    variables of your session, such as your home folder and language. Approval covers its later \
    updates too.";

pub(super) fn plugin_setting(id: &str) -> SharedString {
    format!("{PREFIX}{id}").into()
}

#[derive(Default)]
pub(super) struct Plugins {
    /// The plugins in the order of their pages, which the Kit knows only by
    /// their place.
    order: Vec<String>,
    question: Option<PluginQuestion>,
    /// Why something could not be done, beside the plugin it is about.
    problem: Option<(String, String)>,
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
    /// None while it is not loaded.
    provides: Option<Vec<String>>,
    /// None when they could not be read.
    requests: Option<Vec<String>>,
    failure: Option<String>,
    running_version: Option<String>,
    is_changed: bool,
    is_missing: bool,
    is_removing: bool,
    not_kept: Option<String>,
    standing: Option<String>,
}

impl Shown {
    fn is_bundled(&self) -> bool {
        self.origin == PluginOrigin::Bundled
    }

    fn is_waiting(&self) -> bool {
        matches!(self.approval, PluginApproval::Waiting { .. })
    }

    /// It was neither approved nor denied, and can be.
    fn asks(&self) -> bool {
        self.is_waiting() && self.is_on && self.requests.is_some() && !self.is_removing
    }

    fn new_requests(&self) -> &[Request] {
        match &self.approval {
            PluginApproval::Given { new, .. } => new,
            _ => &[],
        }
    }

    fn wants_attention(&self) -> bool {
        self.asks()
            || !self.new_requests().is_empty()
            || self.failure.is_some()
            || self.is_changed
            || self.is_missing
    }

    fn in_short(&self) -> String {
        if self.is_removing {
            return "Removing…".to_owned();
        }
        if self.requests.is_none() {
            return "What it asks for cannot be read. It cannot be loaded.".to_owned();
        }
        if let PluginApproval::Waiting { .. } = self.approval {
            return if self.is_on {
                format!("Waiting for your approval. {NO_CODE_HAS_RUN}")
            } else {
                format!("Not approved. {NO_CODE_HAS_RUN}")
            };
        }
        if self.failure.is_some() {
            return "It could not be loaded.".to_owned();
        }
        if self.status != PluginStatus::Loaded {
            return "Off".to_owned();
        }
        if self.is_missing {
            return "Its folder is gone. It runs until you turn it off.".to_owned();
        }
        if self.is_changed {
            return "It has changed since it was loaded.".to_owned();
        }
        match &self.approval {
            PluginApproval::Given { new, .. } if !new.is_empty() => {
                "It asks for more than you approved.".to_owned()
            }
            PluginApproval::Given { version, .. } => format!("Approved at {version}"),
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

fn element(kind: &str, id: &str) -> String {
    format!("proofread-plugin-{kind}/{id}")
}

impl SettingsPages {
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
        let Some(shown) = page.checked_sub(PAGES_BEFORE).and_then(|at| before.get(at)) else {
            return;
        };
        let now = self.plugins.order.iter().position(|id| id == shown);
        let is_gone = now.is_none();
        let page_ix = now.map_or(PAGES_BEFORE - 1, |at| at + PAGES_BEFORE);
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
        let is_known = at
            .strip_prefix(PREFIX)
            .is_none_or(|id| self.plugins.order.iter().any(|known| known == id));
        if is_known { at } else { PLUGINS.into() }
    }

    pub(super) fn plugin_question(&self) -> Option<&PluginQuestion> {
        self.plugins.question.as_ref()
    }

    pub(super) fn ask_of_plugin(&mut self, question: PluginQuestion, cx: &mut Context<Self>) {
        self.plugins.problem = None;
        let setting = plugin_setting(&question.id);
        self.plugins.question = Some(question);
        self.show_row(setting, cx);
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
            self.want(plugin_setting(&asked.id), cx);
        }
        cx.notify();
    }

    pub(super) fn say_of_plugin(&mut self, id: &str, problem: String, cx: &mut Context<Self>) {
        self.plugins.problem = Some((id.to_owned(), problem));
        cx.notify();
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
        self.extensions.update(cx, |host, cx| host.look_again(cx));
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
        Shown {
            id: id.to_owned(),
            name: entry.name().to_owned(),
            version: entry.version().to_owned(),
            origin: entry.origin(),
            path: entry.root().display().to_string(),
            is_on,
            status,
            approval: host.approval(id),
            provides: host.provides(id),
            requests: entry
                .requests()
                .map(|requests| requests.iter().map(Request::words).collect()),
            failure: host
                .failure_of(id)
                .map(|failure| failure.message().to_owned()),
            running_version: host.running_version(id).map(str::to_owned),
            is_changed: host.is_changed(id),
            is_missing: entry.is_missing(),
            is_removing: host.is_removing(id),
            not_kept: host.approval_not_kept(id).map(str::to_owned),
            standing: standing_note(&standing, preferences.layers().managed_by(), words),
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
                    "{} Until it can be read, no plugin counts as approved, and an approval you \
                     give lasts until you close Proofread.",
                    sentence(problem)
                ),
            ));
        }
        if let Some(problem) = &self.plugins.folder_problem {
            alerts.push(("proofread-plugins-folder", problem.clone()));
        }
        let mut said = None;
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
        let rows = |is_bundled: bool| -> Vec<SettingItem> {
            shown
                .iter()
                .filter(|plugin| plugin.is_bundled() == is_bundled)
                .map(|plugin| self.plugin_row(plugin))
                .collect()
        };
        let bundled = rows(true);
        if !bundled.is_empty() {
            items.extend(section("Bundled with Proofread", bundled));
        }
        let mut installed = rows(false);
        installed.extend(
            host.problems()
                .iter()
                .enumerate()
                .map(|(at, problem)| problem_row(at, problem.path(), problem.message())),
        );
        if installed.is_empty() {
            installed.push(
                SettingItem::render(|_, _, cx| {
                    status("proofread-plugins-none", "No plugins.".to_owned(), cx)
                })
                .keywords(["installed"]),
            );
        }
        let folder = format!(
            "A plugin is a folder in {}. It runs only after you approve it, and stays approved \
             when it updates.",
            host.plugin_dir().display()
        );
        items.extend(section("Installed by you", installed));
        self.page("All plugins", IconName::Blocks)
            .group(whole_page(items).footer(move |_, _| foot(folder.clone())))
    }

    fn waiting_strip(&self, plugin: &Shown) -> SettingItem {
        let (id, name) = (plugin.id.clone(), plugin.name.clone());
        let app = self.app.clone();
        SettingItem::render(move |_, _, cx| {
            let words = format!("{name} is waiting for your approval");
            strip(
                &element("waiting", &id),
                &words,
                NO_CODE_HAS_RUN,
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
                        .child(
                            Button::new(element("open", &id))
                                .small()
                                .ghost()
                                .label("Open")
                                .accessibility_label(format!("Open {name}"))
                                .on_click(open_page(&app, &id)),
                        )
                        .children(switch.as_ref().map(|switch| switch("list"))),
                )
                .into_any_element()
        })
        .keywords([plugin.name.clone(), plugin.id.clone(), plugin.in_short()])
    }

    /// What runs counts as on, though its switch was turned off in a file.
    fn switch_of(&self, plugin: &Shown) -> impl Fn(&str) -> AnyElement + 'static {
        let is_on = plugin.is_on || plugin.status == PluginStatus::Loaded;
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
        let icon = if plugin.wants_attention() {
            IconName::CircleAlert
        } else {
            IconName::Blocks
        };
        let mut items = vec![self.plugin_top(&plugin)];
        items.extend(self.plugin_account(&plugin, cx));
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
        items.extend(section("Asks for", asks));
        if !plugin.is_bundled() {
            items.extend(self.plugin_end(&plugin));
        }
        self.page(plugin.name, icon).group(whole_page(items))
    }

    /// Its switch, or the way to approve it, and what has to be known now.
    fn plugin_top(&self, plugin: &Shown) -> SettingItem {
        let setting = plugin_setting(&plugin.id);
        let id = plugin.id.clone();
        let identity = if plugin.is_bundled() {
            format!("Bundled with Proofread · {}", plugin.version)
        } else {
            format!("Installed by you · {} · {}", plugin.id, plugin.version)
        };
        let question = self
            .plugins
            .question
            .clone()
            .filter(|question| question.id == plugin.id);
        let has_switch = !plugin.is_waiting() && plugin.requests.is_some() && !plugin.is_removing;
        let switch = has_switch.then(|| self.switch_of(plugin));
        let mut alerts = Vec::new();
        if let Some(failure) = &plugin.failure {
            alerts.push((
                "failure",
                format!("It could not be loaded: {}", sentence(failure)),
            ));
        }
        if let Some((of, problem)) = &self.plugins.problem
            && *of == plugin.id
        {
            alerts.push(("problem", problem.clone()));
        }
        if let Some(why) = &plugin.not_kept {
            let what = if plugin.is_waiting() {
                "That you withdrew your approval is not saved, so it runs again at the next start."
            } else {
                "Your approval lasts until you close Proofread."
            };
            alerts.push(("not-kept", format!("{} {what}", sentence(why))));
        }
        let mut notes = Vec::new();
        if plugin.is_removing {
            notes.push("Removing…".to_owned());
        }
        if plugin.status == PluginStatus::Loaded && !plugin.is_on {
            notes.push(
                "It was turned off in a file, and runs on because the review needs it.".to_owned(),
            );
        }
        if let Some(standing) = plugin.standing.clone().filter(|_| has_switch) {
            notes.push(standing);
        }
        let name = plugin.name.clone();
        let app = self.app.clone();
        let asks = plugin.is_waiting() && plugin.requests.is_some() && !plugin.is_removing;
        let is_denied = !plugin.is_on;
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
        let failed = plugin.failure.is_some();
        let grew = (!plugin.new_requests().is_empty()).then(|| {
            let new: Vec<String> = plugin.new_requests().iter().map(Request::words).collect();
            let runs = if plugin.status == PluginStatus::Loaded && !plugin.is_changed {
                " It is running with these."
            } else {
                ""
            };
            (
                format!("Version {} asks for more than you approved", plugin.version),
                format!("New: {}.{runs}", new.join(", ")),
            )
        });
        let reload = (plugin.is_changed).then(|| {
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
        let is_missing = plugin.is_missing;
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
            let approve = asks.then(|| {
                let words = if is_denied {
                    format!("Not approved. {NO_CODE_HAS_RUN}")
                } else {
                    format!("{name} is waiting for your approval. {NO_CODE_HAS_RUN}")
                };
                column()
                    .child(status(element("state", &id), words, cx))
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
                                    .on_click(act(|app, id, window, cx| {
                                        app.approve_plugin(id, window, cx);
                                    })),
                            )
                            .when(!is_denied, |line| {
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
                    .child(top)
                    .children(question.as_ref().map(|question| ask(question, &app, cx)))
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
                    .children(approve)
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
                    .when(is_missing, |body| {
                        body.child(strip(
                            &element("missing", &id),
                            "Its folder is gone",
                            "It runs until you turn it off or close Proofread.",
                            None,
                            cx,
                        ))
                    })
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
            "on, off, approve, deny, reload".to_owned(),
        ])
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
        let is_removable = !plugin.is_removing && !plugin.is_missing;
        let path = plugin.path.clone();
        let row = SettingItem::render(move |_, _, cx| {
            column()
                .child(status(element("path", &id), path.clone(), cx))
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
                .into_any_element()
        })
        .keywords(["folder, remove, delete, uninstall, withdraw approval"]);
        section("Where it is", vec![row])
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
fn whole_page(items: Vec<SettingItem>) -> SettingGroup {
    SettingGroup::new().items(items)
}

fn section(title: &'static str, rows: Vec<SettingItem>) -> Vec<SettingItem> {
    under_heading(title, rows)
}

/// Narrower than this, what stands beside the words goes below them.
const WORDS_WIDTH: gpui_kit::Rems = proofread_theme::at_base(130.);

fn column() -> Div {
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

fn status(id: impl Into<SharedString>, words: String, cx: &App) -> AnyElement {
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

fn alert(id: impl Into<SharedString>, words: String, cx: &App) -> AnyElement {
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
        .danger()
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
        .child(answers(cancel, confirm))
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
