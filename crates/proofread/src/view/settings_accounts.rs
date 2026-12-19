use std::collections::BTreeMap;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::{Div, Focusable as _, SharedString};
use proofread_clock::{Clock, relative};
use proofread_extensions::{
    AccessPage, AccountCheck, AccountNote, ForgeAccount, ForgeCapability,
    ForgeProviderContribution, ForgeSignIn, KeptAccount, Standing,
};
use proofread_theme::{BODY, SMALL, TITLE, at_base};

use super::settings_pages::{SettingsPages, foot, headed, row_id};
use super::*;
use crate::review_index::short_place;

/// The setting the palette and the gear name when they mean no provider.
pub(super) const ACCOUNTS: &str = "accounts";

const TOKEN_WIDTH: Rems = at_base(300.);

const WITHOUT_AN_ACCOUNT: &str = "Public pull requests open without an account. Private ones, \
    replies and sending a review need one.";

pub(super) fn account_setting(provider: &str) -> SharedString {
    format!("account/{provider}").into()
}

fn unused_setting(provider: &str) -> SharedString {
    format!("account-unused/{provider}").into()
}

/// What the account is wanted for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AccountReason {
    pub(super) title: String,
    pub(super) about: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    /// The ways to connect, in place of the account there is.
    Ways,
    Token,
    Disconnect,
}

struct Row {
    token: Entity<InputState>,
    focus: FocusHandle,
    /// What the row showed, to tell when its controls became others.
    step: Step,
    _typed: Subscription,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Step {
    #[default]
    None,
    Kept,
    Checking,
    Starting,
    Code,
}

/// What the accounts page holds beside what the host knows.
#[derive(Default)]
pub(super) struct Accounts {
    rows: BTreeMap<String, Row>,
    open: Option<(String, Open)>,
    /// The provider a token was handed over for, until the answer.
    asked: Option<String>,
    problem: Option<(String, String)>,
    reason: Option<(String, AccountReason)>,
    /// Read when the host changes, not when the page is drawn: they are files.
    known: BTreeMap<String, ForgeAccount>,
    unused: Vec<KeptAccount>,
    /// The token not in use whose removal is asked about.
    removing: Option<String>,
    unused_problem: Option<(String, String)>,
}

impl Accounts {
    fn open_at(&self, provider: &str) -> Option<Open> {
        self.open
            .as_ref()
            .filter(|(of, _)| of == provider)
            .map(|(_, open)| *open)
    }
}

impl SettingsPages {
    pub(super) fn read_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.extensions.read(cx);
        self.accounts.known = host
            .forge_providers()
            .iter()
            .map(|provider| {
                let id = provider.id().to_owned();
                let account = host.forge_account(&id);
                (id, account)
            })
            .collect();
        self.accounts.unused = host.unused_forge_accounts();
        let known = &self.accounts.known;
        self.accounts.rows.retain(|id, _| known.contains_key(id));
        let new: Vec<String> = known
            .keys()
            .filter(|id| !self.accounts.rows.contains_key(*id))
            .cloned()
            .collect();
        for id in new {
            let token = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Paste an access token")
                    .masked(true)
            });
            let provider = id.clone();
            let typed = cx.subscribe(&token, move |this, _, event, cx| match event {
                InputEvent::PressEnter { .. } => this.enter_token(&provider, cx),
                InputEvent::Change if this.accounts.problem.take().is_some() => cx.notify(),
                _ => {}
            });
            self.accounts.rows.insert(
                id,
                Row {
                    token,
                    focus: cx.focus_handle(),
                    step: Step::default(),
                    _typed: typed,
                },
            );
        }
    }

    /// The host answered, or something else there changed.
    pub(super) fn follow_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_accounts(window, cx);
        // The host tells of much else, and only a keyboard that was in the row
        // follows what became of it.
        let is_in = |row: &Row, window: &Window, cx: &App| {
            row.focus.contains_focused(window, cx) || window.focused(cx).is_none()
        };
        if let Some(provider) = self.accounts.asked.clone() {
            let account = self.accounts.known.get(&provider);
            if account.is_none_or(|account| account.checking.is_none()) {
                self.accounts.asked = None;
                let refused = account
                    .is_some_and(|account| matches!(account.note, Some(AccountNote::NotSaved(_))));
                if !refused {
                    self.clear_account_form(&provider, window, cx);
                } else if let Some(row) = self.accounts.rows.get(&provider)
                    && is_in(row, window, cx)
                {
                    row.token.focus_handle(cx).focus(window, cx);
                }
            }
        }
        let host = self.extensions.read(cx);
        let mut moved = None;
        for (provider, row) in &mut self.accounts.rows {
            let account = self.accounts.known.get(provider);
            let step = match host.forge_sign_in(provider) {
                Some(ForgeSignIn::Starting) => Step::Starting,
                Some(ForgeSignIn::Waiting { .. }) => Step::Code,
                _ if account.is_some_and(|it| it.checking == Some(AccountCheck::Entered)) => {
                    Step::Checking
                }
                _ if account.is_some_and(|it| it.is_kept) => Step::Kept,
                _ => Step::None,
            };
            let changed = std::mem::replace(&mut row.step, step) != step;
            // While a token is asked about, its form stays.
            if changed && self.accounts.asked.is_none() && is_in(row, window, cx) {
                moved = Some(account_setting(provider));
            }
        }
        if let Some(row) = moved {
            self.want(row, cx);
        }
        cx.notify();
    }

    /// Why the settings were opened at this provider's account.
    pub(super) fn say_why(
        &mut self,
        provider: &str,
        reason: Option<AccountReason>,
        cx: &mut Context<Self>,
    ) {
        self.accounts.reason = reason.map(|reason| (provider.to_owned(), reason));
        cx.notify();
    }

    /// The row a provider's account is in, for the one that stands for all.
    pub(super) fn first_account(&self, cx: &App) -> Option<SharedString> {
        let host = self.extensions.read(cx);
        let provider = host.forge_providers().into_iter().next()?;
        Some(account_setting(provider.id()))
    }

    /// Takes the typed token with it.
    fn clear_account_form(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.accounts.open = None;
        self.accounts.problem = None;
        self.accounts.asked.take_if(|asked| asked == provider);
        if let Some(row) = self.accounts.rows.get(provider) {
            row.token
                .update(cx, |token, cx| token.set_value("", window, cx));
        }
    }

    /// The person closed it, so the keyboard stays in the row.
    fn close_account_form(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_account_form(provider, window, cx);
        self.want(account_setting(provider), cx);
    }

    fn open_account(
        &mut self,
        provider: &str,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_account_form(provider, window, cx);
        self.accounts.open = Some((provider.to_owned(), open));
        // What was said of an earlier token is not about the next one.
        self.extensions.update(cx, |host, cx| {
            host.end_forge_account_attempts_for(provider, cx)
        });
        cx.notify();
    }

    fn enter_token(&mut self, provider: &str, cx: &mut Context<Self>) {
        if self.accounts.asked.is_some() {
            return;
        }
        let Some(row) = self.accounts.rows.get(provider) else {
            return;
        };
        let typed = row.token.read(cx).value().to_string();
        self.accounts.problem = None;
        self.accounts.asked = Some(provider.to_owned());
        let asked = self.extensions.update(cx, |host, cx| {
            host.enter_forge_account(provider, &typed, cx)
        });
        if let Err(problem) = asked {
            self.accounts.asked = None;
            self.accounts.problem = Some((provider.to_owned(), problem));
        }
        cx.notify();
    }

    fn cancel_account(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions.update(cx, |host, cx| {
            host.end_forge_account_attempts_for(provider, cx)
        });
        self.close_account_form(provider, window, cx);
    }

    fn sign_in(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_account_form(provider, window, cx);
        let started = self
            .extensions
            .update(cx, |host, cx| host.start_forge_sign_in(provider, cx));
        if let Err(problem) = started {
            self.accounts.problem = Some((provider.to_owned(), problem));
        }
        cx.notify();
    }

    fn check_account(&mut self, provider: &str, cx: &mut Context<Self>) {
        let asked = self
            .extensions
            .update(cx, |host, cx| host.check_forge_account(provider, cx));
        self.accounts.problem = asked.err().map(|problem| (provider.to_owned(), problem));
        cx.notify();
    }

    fn disconnect(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.extensions.update(cx, |host, cx| {
            let gone = host.disconnect_forge_account(provider);
            cx.notify();
            gone
        });
        self.close_account_form(provider, window, cx);
        self.accounts.problem = gone.err().map(|problem| (provider.to_owned(), problem));
        self.read_accounts(window, cx);
    }

    fn ask_to_remove(&mut self, provider: Option<&str>, cx: &mut Context<Self>) {
        self.accounts.unused_problem = None;
        self.accounts.removing = provider.map(str::to_owned);
        cx.notify();
    }

    fn remove_unused(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.extensions.update(cx, |host, cx| {
            let gone = host.forget_unused_forge_account(provider);
            cx.notify();
            gone
        });
        self.ask_to_remove(None, cx);
        self.accounts.unused_problem = gone.err().map(|problem| (provider.to_owned(), problem));
        self.read_accounts(window, cx);
        let next = match &self.accounts.unused_problem {
            Some(_) => Some(unused_setting(provider)),
            None => self.first_account(cx),
        };
        self.want(next.unwrap_or_else(|| ACCOUNTS.into()), cx);
    }

    pub(super) fn accounts_page(&self, cx: &App) -> SettingPage {
        let host = self.extensions.read(cx);
        let providers = host.forge_providers();
        let mut groups: Vec<SettingGroup> = providers
            .iter()
            .map(|provider| {
                headed(
                    provider.title().to_owned(),
                    vec![self.account_row(provider, cx)],
                )
            })
            .collect();
        if providers.is_empty() {
            let none = "No plugin that is loaded uses an account.";
            groups.push(SettingGroup::new().item(
                SettingItem::render(move |_, _, _| foot(none.to_owned())).keywords(["Accounts"]),
            ));
        }
        if !self.accounts.unused.is_empty() {
            let rows = self
                .accounts
                .unused
                .iter()
                .map(|kept| self.unused_row(kept, &providers, cx))
                .collect();
            groups.push(headed("Not in use", rows));
        }
        let last = groups.len() - 1;
        let groups = groups.into_iter().enumerate().map(|(at, group)| {
            if at < last {
                return group;
            }
            group.footer(|_, _| {
                div()
                    .pt_2()
                    .child(foot(
                        "Access tokens are kept on this computer, in files only you can read. \
                     Remote repositories use your ssh configuration, so there is nothing to \
                     sign in to for them here."
                            .to_owned(),
                    ))
                    .into_any_element()
            })
        });
        self.page("Accounts", IconName::CircleUser).groups(groups)
    }

    fn account_row(&self, provider: &ForgeProviderContribution, cx: &App) -> SettingItem {
        let host = self.extensions.read(cx);
        let id = provider.id();
        let setting = account_setting(id);
        let title = provider.title().to_owned();
        let name = format!("{title} account");
        let row = AccountRow {
            pages: self.this.clone(),
            provider: id.to_owned(),
            origin: host.forge_account_origin(id),
            account: self.accounts.known.get(id).cloned().unwrap_or_default(),
            sign_in: host
                .forge_offers_sign_in(id)
                .then(|| host.forge_sign_in(id).cloned()),
            checks: provider.supports(ForgeCapability::Account),
            note: provider.token_note().map(str::to_owned),
            access_pages: provider.access_pages().to_vec(),
            open: self.accounts.open_at(id),
            token: self.accounts.rows.get(id).map(|row| row.token.clone()),
            focus: self.accounts.rows.get(id).map(|row| row.focus.clone()),
            problem: self
                .accounts
                .problem
                .as_ref()
                .filter(|(of, _)| of == id)
                .map(|(_, problem)| problem.clone()),
            reason: self
                .accounts
                .reason
                .as_ref()
                .filter(|(of, _)| of == id)
                .map(|(_, reason)| reason.clone()),
            title,
        };
        let field = self.field(setting.clone(), name.clone().into(), String::new());
        SettingItem::render(move |_, _, cx| field(row.render(cx)))
            .id(row_id(&setting))
            .keywords([
                "Accounts".to_owned(),
                name,
                "Access token".to_owned(),
                "sign in, connect, disconnect".to_owned(),
            ])
    }

    fn unused_row(
        &self,
        kept: &KeptAccount,
        providers: &[ForgeProviderContribution],
        cx: &App,
    ) -> SettingItem {
        let provider = kept.provider.clone();
        let loaded = providers.iter().find(|entry| entry.id() == provider);
        let about = match (&kept.origin, loaded) {
            (None, _) => "Its file names no address, so the token is sent nowhere.".to_owned(),
            (Some(origin), None) => {
                format!("Kept for a plugin that is not loaded. Token for {origin}.")
            }
            (Some(origin), Some(entry)) => {
                let now = self
                    .extensions
                    .read(cx)
                    .forge_account_origin(&provider)
                    .map(|now| format!(" {} is at {now} now.", entry.title()))
                    .unwrap_or_default();
                format!(
                    "Token for {origin}, and it is sent nowhere else.{now} Connecting an \
                     account above replaces it."
                )
            }
        };
        let setting = unused_setting(&provider);
        let title = loaded.map_or_else(|| provider.clone(), |entry| entry.title().to_owned());
        let keywords = [
            "Accounts".to_owned(),
            "Access token".to_owned(),
            title.clone(),
            about.clone(),
        ];
        let problem = self
            .accounts
            .unused_problem
            .as_ref()
            .filter(|(of, _)| *of == provider)
            .map(|(_, problem)| problem.clone());
        let is_asking = self.accounts.removing.as_ref() == Some(&provider);
        let about = if is_asking {
            let which = match &kept.origin {
                Some(origin) => format!("Remove the token for {origin}?"),
                None => "Remove this token?".to_owned(),
            };
            format!("{which} It is deleted from this computer.")
        } else {
            about
        };
        let field = self.field(setting.clone(), title.clone().into(), about.clone());
        let pages = self.this.clone();
        SettingItem::render(move |_, _, cx| {
            let muted = cx.theme().muted_foreground;
            let body = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(at_base(160.))
                        .child(title.clone())
                        .child(
                            div()
                                .text_size(SMALL)
                                .when(!is_asking, |about| about.text_color(muted))
                                .child(about.clone()),
                        ),
                );
            let body = if is_asking {
                let cancel = press(&pages, &provider, |pages, provider, _, cx| {
                    pages.ask_to_remove(None, cx);
                    pages.want(unused_setting(provider), cx);
                });
                let remove = press(&pages, &provider, |pages, provider, window, cx| {
                    pages.remove_unused(provider, window, cx);
                });
                body.child(answers(
                    Button::new("proofread-account-unused-cancel")
                        .small()
                        .ghost()
                        .label("Cancel")
                        .on_click(cancel),
                    Button::new("proofread-account-unused-confirm")
                        .small()
                        .danger()
                        .label("Remove")
                        .accessibility_label(format!("Remove the {title} token"))
                        .on_click(remove),
                ))
            } else {
                body.child(
                    Button::new(gpui_kit::ElementId::Name(
                        format!("proofread-account-unused-remove/{provider}").into(),
                    ))
                    .small()
                    .outline()
                    .label("Remove…")
                    .accessibility_label(format!("Remove the {title} token…"))
                    .on_click(press(
                        &pages,
                        &provider,
                        |pages, provider, _, cx| {
                            pages.ask_to_remove(Some(provider), cx);
                            pages.want(unused_setting(provider), cx);
                        },
                    )),
                )
            };
            field(
                div().child(body).children(
                    problem
                        .clone()
                        .map(|problem| alert("proofread-account-unused-problem", problem, cx)),
                ),
            )
        })
        .id(row_id(&setting))
        .keywords(keywords)
    }
}

fn press(
    pages: &gpui_kit::WeakEntity<SettingsPages>,
    of: &str,
    run: impl Fn(&mut SettingsPages, &str, &mut Window, &mut Context<SettingsPages>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let (pages, of) = (pages.clone(), of.to_owned());
    move |_, window, cx| {
        pages
            .update(cx, |pages, cx| run(pages, &of, window, cx))
            .ok();
    }
}

/// The keyboard comes to the way out first, though it is read last.
pub(super) fn answers(cancel: Button, confirm: Button) -> Div {
    div()
        .flex()
        .flex_row_reverse()
        .justify_end()
        .gap_2()
        .child(cancel)
        .child(confirm)
}

fn alert(id: &'static str, words: String, cx: &App) -> AnyElement {
    div()
        .id(id)
        .role(Role::Alert)
        .test_support()
        .aria_label(words.clone())
        .text_size(SMALL)
        .text_color(cx.theme().danger)
        .child(words)
        .into_any_element()
}

pub(super) fn sentence(words: &str) -> String {
    let words = words.trim_end();
    if words.ends_with(['.', '!', '?']) {
        words.to_owned()
    } else {
        format!("{words}.")
    }
}

struct AccountRow {
    pages: gpui_kit::WeakEntity<SettingsPages>,
    provider: String,
    title: String,
    origin: Option<String>,
    account: ForgeAccount,
    /// None: not offered. Some(None): offered, and not started.
    sign_in: Option<Option<ForgeSignIn>>,
    checks: bool,
    note: Option<String>,
    access_pages: Vec<AccessPage>,
    open: Option<Open>,
    token: Option<Entity<InputState>>,
    focus: Option<FocusHandle>,
    problem: Option<String>,
    reason: Option<AccountReason>,
}

impl AccountRow {
    fn render(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let explanation = match &self.origin {
            Some(origin) => format!(
                "Token for {origin}. It is sent nowhere else, and the {} plugin never \
                 receives it.",
                self.title
            ),
            None => format!(
                "Proofread sends an access token only to an https:// address, and {} names \
                 none, so no account can be connected.",
                self.title
            ),
        };
        let row = div()
            .flex()
            .flex_col()
            .gap_3()
            .text_size(BODY)
            .when_some(self.focus.clone(), |row, focus| row.track_focus(&focus))
            .when_some(self.reason.clone(), |row, reason| {
                row.child(
                    div()
                        .id("proofread-account-reason")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(format!("{}. {}", reason.title, reason.about))
                        .px(proofread_theme::INSET)
                        .py_2()
                        .rounded(theme.radius)
                        .bg(theme.accent)
                        .text_color(theme.accent_foreground)
                        .font_medium()
                        .child(reason.title),
                )
            });
        // The controls come first, so that they are in view where little is.
        row.when(self.origin.is_some(), |row| row.child(self.body(cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(
                        self.reason
                            .as_ref()
                            .map(|reason| self.words(reason.about.clone(), cx)),
                    )
                    .when(self.origin.is_some() && !self.account.is_kept, |about| {
                        about.child(self.words(WITHOUT_AN_ACCOUNT, cx))
                    })
                    .child(
                        div()
                            .id("proofread-account-explanation")
                            .role(Role::Label)
                            .test_support()
                            .aria_label(explanation.clone())
                            .text_size(SMALL)
                            .text_color(theme.muted_foreground)
                            .child(explanation),
                    ),
            )
    }

    fn body(&self, cx: &App) -> AnyElement {
        if let Some(Some(sign_in)) = &self.sign_in
            && let Some(waiting) = self.signing_in(sign_in, cx)
        {
            return waiting;
        }
        if self.sign_in.is_none() && !self.account.is_kept {
            // With no other way to connect, the field is there at once.
            return self.token_form(false, cx);
        }
        if self.account.checking == Some(AccountCheck::Entered) && self.open != Some(Open::Token) {
            return self.checking(cx);
        }
        match (self.open, self.account.is_kept) {
            (Some(Open::Token), _) => self.token_form(true, cx),
            (Some(Open::Disconnect), true) => self.question(cx),
            (Some(Open::Ways), true) => self.ways(true, cx),
            (_, true) => self.kept(cx),
            (_, false) => self.ways(false, cx),
        }
    }

    fn words(&self, words: impl Into<String>, cx: &App) -> AnyElement {
        div()
            .text_size(SMALL)
            .text_color(cx.theme().muted_foreground)
            .child(words.into())
            .into_any_element()
    }

    fn buttons(&self) -> Div {
        div().flex().flex_wrap().items_center().gap_2()
    }

    fn cancel(&self) -> Button {
        Button::new("proofread-account-cancel")
            .small()
            .ghost()
            .label("Cancel")
            .on_click(press(
                &self.pages,
                &self.provider,
                |pages, of, window, cx| {
                    pages.cancel_account(of, window, cx);
                },
            ))
    }

    fn opens(&self, button: Button, open: Open) -> Button {
        button.small().on_click(press(
            &self.pages,
            &self.provider,
            move |pages, of, window, cx| {
                pages.open_account(of, open, window, cx);
            },
        ))
    }

    /// A way back, when there is one, is a kept account.
    fn ways(&self, has_way_back: bool, cx: &App) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                self.buttons()
                    .child(
                        Button::new("proofread-account-sign-in")
                            .small()
                            .primary()
                            .label(format!("Sign in on {}…", self.title))
                            .on_click(press(
                                &self.pages,
                                &self.provider,
                                |pages, of, window, cx| pages.sign_in(of, window, cx),
                            )),
                    )
                    .child(
                        self.opens(
                            Button::new("proofread-account-paste")
                                .outline()
                                .label("Paste an access token…"),
                            Open::Token,
                        ),
                    )
                    .when(has_way_back, |buttons| buttons.child(self.cancel())),
            )
            .children(
                self.went_wrong()
                    .map(|problem| alert("proofread-account-sign-in-problem", problem, cx)),
            )
            .into_any_element()
    }

    /// What came of the last try to connect, in whichever form the row is now.
    fn went_wrong(&self) -> Option<String> {
        let failed = match &self.sign_in {
            Some(Some(ForgeSignIn::Failed(why))) if self.account.is_kept => Some(format!(
                "{} The account you had is as it was.",
                sentence(why)
            )),
            Some(Some(ForgeSignIn::Failed(why))) => Some(why.clone()),
            _ => None,
        };
        failed
            .or_else(|| self.problem.clone())
            .or_else(|| self.not_saved())
    }

    fn not_saved(&self) -> Option<String> {
        match &self.account.note {
            Some(AccountNote::NotSaved(why)) if self.account.is_kept => Some(format!(
                "{} It was not saved, and the account you had is as it was.",
                sentence(why)
            )),
            Some(AccountNote::NotSaved(why)) => {
                Some(format!("{} It was not saved.", sentence(why)))
            }
            _ => None,
        }
    }

    fn token_form(&self, has_way_back: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let is_checking = self.account.checking == Some(AccountCheck::Entered);
        let asked = if self.checks {
            format!("{} is asked once, now, whether it works.", self.title)
        } else {
            format!(
                "The {} plugin cannot say whether a token works, so it is saved unchecked.",
                self.title
            )
        };
        let note = self
            .note
            .iter()
            .cloned()
            .chain(std::iter::once(asked))
            .collect::<Vec<_>>()
            .join(" ");
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .child("Access token")
                    .children(self.token.as_ref().map(|token| {
                        Input::new(token)
                            .id("proofread-account-token")
                            .small()
                            .w(TOKEN_WIDTH)
                            .max_w_full()
                            .disabled(is_checking)
                            .aria_label("Access token")
                    })),
            )
            .children(
                self.went_wrong()
                    .map(|problem| alert("proofread-account-problem", problem, cx)),
            )
            .child(
                div()
                    .id("proofread-account-token-note")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(note.clone())
                    .text_size(SMALL)
                    .text_color(theme.muted_foreground)
                    .child(note),
            )
            .child(
                self.buttons()
                    .child(
                        Button::new("proofread-account-connect")
                            .small()
                            .primary()
                            .label("Connect")
                            .accessibility_label(format!("Connect the {} account", self.title))
                            .disabled(is_checking)
                            .on_click(press(&self.pages, &self.provider, |pages, of, _, cx| {
                                pages.enter_token(of, cx)
                            })),
                    )
                    .when(has_way_back || is_checking, |buttons| {
                        buttons.child(self.cancel())
                    })
                    .when(is_checking, |buttons| {
                        buttons.child(loading::busy_line(
                            "proofread-account-checking",
                            format!("Checking with {}", self.title),
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    fn checking(&self, cx: &App) -> AnyElement {
        self.buttons()
            .child(loading::busy_line(
                "proofread-account-checking",
                format!("Checking with {}", self.title),
                cx,
            ))
            .child(self.cancel())
            .into_any_element()
    }

    fn signing_in(&self, sign_in: &ForgeSignIn, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        match sign_in {
            ForgeSignIn::Failed(_) => None,
            ForgeSignIn::Starting => Some(
                self.buttons()
                    .child(loading::busy_line(
                        "proofread-account-starting",
                        format!("Asking {} for a code", self.title),
                        cx,
                    ))
                    .child(self.cancel())
                    .into_any_element(),
            ),
            ForgeSignIn::Waiting { code, page } => {
                let shown = page.trim_start_matches("https://").to_owned();
                let open = {
                    let (code, page) = (code.clone(), page.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(code.clone()));
                        cx.open_url(&page);
                    }
                };
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .id("proofread-account-code")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(format!("Code {code}"))
                                .text_size(TITLE)
                                .font_family(theme.mono_font_family.clone())
                                .font_medium()
                                .child(code.clone()),
                        )
                        .child(self.words(
                            format!(
                                "Enter this code at {shown}. Proofread connects the account \
                                 once you approve it there."
                            ),
                            cx,
                        ))
                        .child(
                            self.buttons()
                                .child(
                                    Button::new("proofread-account-open")
                                        .small()
                                        .primary()
                                        .label(format!("Copy code and open {}", self.title))
                                        .on_click(open),
                                )
                                .child(self.cancel())
                                .child(loading::busy_line(
                                    "proofread-account-waiting",
                                    "Waiting for approval",
                                    cx,
                                )),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    fn question(&self, cx: &App) -> AnyElement {
        let who = self
            .account
            .record
            .as_ref()
            .and_then(|record| record.login.clone())
            .unwrap_or_else(|| format!("the {} account", self.title));
        let about = format!(
            "The token is removed from this computer. Private pull requests then do not \
             open, and replies and reviews cannot be sent until you connect again. What you \
             wrote is kept. The token itself works until you take it back on {}.",
            self.title
        );
        let disconnect = Button::new("proofread-account-disconnect-confirm")
            .small()
            .danger()
            .label("Disconnect")
            .accessibility_label(format!("Disconnect {who}"))
            .on_click(press(
                &self.pages,
                &self.provider,
                |pages, of, window, cx| {
                    pages.disconnect(of, window, cx);
                },
            ));
        div()
            .id("proofread-account-question")
            .role(Role::Group)
            .test_support()
            .aria_label(format!("Disconnect {who}? {about}"))
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_medium().child(format!("Disconnect {who}?")))
            .child(self.words(about, cx))
            .child(self.buttons().child(answers(self.cancel(), disconnect)))
            .when(!self.access_pages.is_empty(), |question| {
                question.child(self.buttons().children(self.access_buttons()))
            })
            .into_any_element()
    }

    fn access_buttons(&self) -> impl Iterator<Item = Button> {
        self.access_pages.iter().enumerate().map(|(at, page)| {
            let address = page.address.clone();
            Button::new(gpui_kit::ElementId::Name(
                format!("proofread-account-access-page/{at}").into(),
            ))
            .small()
            .ghost()
            .icon(IconName::ExternalLink)
            .label(page.title.clone())
            .accessibility_label(format!("{} on {}", page.title, self.title))
            .tooltip(address.clone())
            .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&address))
        })
    }

    fn kept(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let title = &self.title;
        let record = self.account.record.as_ref();
        let login = record.and_then(|record| record.login.clone());
        let when = record.map(|record| {
            relative(
                Clock::now(cx),
                i64::try_from(record.checked_at).unwrap_or(i64::MAX),
            )
        });
        let when = when.unwrap_or_default();
        let standing = record.map(|record| &record.standing);
        let (badge, about, is_wrong) = match standing {
            None if self.checks => (
                "Not checked yet",
                format!("{title} has not been asked whose token this is."),
                false,
            ),
            None => (
                "Not checked yet",
                format!("The {title} plugin cannot say whether a token works."),
                false,
            ),
            Some(Standing::Accepted) => (
                "Connected",
                format!("{title} accepts this account. Checked {when}."),
                false,
            ),
            Some(Standing::Refused) => (
                "Refused",
                format!(
                    "{title} refused this account {when} (HTTP 401). Your findings and drafts \
                     are safe. Replies and reviews cannot be sent until you connect \
                     again."
                ),
                true,
            ),
            Some(Standing::Limited(limit)) => {
                let met = limit.met.as_ref();
                let place = met.and_then(|met| short_place(&met.address));
                let why = match place {
                    Some(place) => format!("Refused for {place}: {}", sentence(&limit.why)),
                    None => sentence(&limit.why),
                };
                let knows = self.account.note == Some(AccountNote::LimitStands);
                let next = match (met.is_some(), knows) {
                    (true, true) => format!(
                        "{title} knows this token. This clears once the same request succeeds."
                    ),
                    (true, false) => "This clears once the same request succeeds.".to_owned(),
                    (false, _) => "Check again once that is changed.".to_owned(),
                };
                ("Limited", format!("{why} Seen {when}. {next}"), true)
            }
        };
        let later = match &self.account.note {
            Some(AccountNote::NotChecked(why)) => {
                let kept = if record.is_none() {
                    "The token is saved."
                } else {
                    "The account is as it was."
                };
                Some(format!("{} {kept} Check it later.", sentence(why)))
            }
            _ => None,
        };
        // A reason to act stays beside it.
        let about = match later {
            Some(later) if is_wrong => format!("{about} {later}"),
            Some(later) => later,
            None => about,
        };
        let name = login.unwrap_or_else(|| "Token saved".to_owned());
        let status = format!("{name}. {badge}. {about}");
        let is_checking = self.account.checking == Some(AccountCheck::Kept);
        let check = self.checks.then(|| {
            Button::new("proofread-account-check")
                .small()
                .outline()
                .label(if record.is_some() {
                    "Check again"
                } else {
                    "Check now"
                })
                .loading(is_checking)
                .disabled(is_checking)
                .on_click(press(&self.pages, &self.provider, |pages, of, _, cx| {
                    pages.check_account(of, cx);
                }))
        });
        let again = standing == Some(&Standing::Refused);
        let ways = if self.sign_in.is_some() {
            Open::Ways
        } else {
            Open::Token
        };
        let replace = self.opens(
            Button::new("proofread-account-replace")
                .outline()
                .label(if again {
                    "Connect again…"
                } else {
                    "Replace token…"
                }),
            ways,
        );
        let disconnect = self.opens(
            Button::new("proofread-account-disconnect")
                .ghost()
                .label("Disconnect…"),
            Open::Disconnect,
        );
        let buttons = if again {
            self.buttons().child(replace).children(check)
        } else {
            self.buttons().children(check).child(replace)
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("proofread-account-status")
                    .role(if is_wrong { Role::Alert } else { Role::Status })
                    .test_support()
                    .aria_label(status)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .when(is_wrong, |line| {
                                line.child(
                                    gpui_kit::component::Icon::new(IconName::TriangleAlert)
                                        .small()
                                        .text_color(theme.warning),
                                )
                            })
                            .child(div().font_medium().child(name))
                            .child(
                                div()
                                    .px_1()
                                    .rounded(theme.radius)
                                    .bg(theme.group_box)
                                    .text_size(SMALL)
                                    .text_color(theme.muted_foreground)
                                    .child(badge),
                            ),
                    )
                    .child(
                        div()
                            .text_size(SMALL)
                            .text_color(if is_wrong {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .child(about),
                    ),
            )
            .children(
                self.went_wrong()
                    .map(|problem| alert("proofread-account-problem", problem, cx)),
            )
            .child(buttons.child(disconnect))
            .into_any_element()
    }
}
