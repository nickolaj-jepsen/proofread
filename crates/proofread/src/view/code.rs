//! Asking about the names in code: who may answer, how far the answer is, and
//! the card under the name's line. The lists that its buttons open are
//! [`super::lookup`]'s.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use proofread_comparison::{Side, SnapshotId};
use proofread_language::{
    Answer, Ask, Definition, Failure, Found, Isolation, Language, Languages, Place as Spot,
    Progress, Question, Source, Stage, Tree, is_server,
};
use proofread_preferences::language_server;
use proofread_ui_reader::code_card::{CardDefinition, CardState, CodeCard};
use proofread_ui_reader::names::{NameAsk, NamePick};

use super::code_ground::{Ground, Held};
use super::code_places::Trail;
use super::lookup::{Aside, Lookup, Overlay};
use super::lookup_list::Listing;
use super::settings_code::CODE_NAVIGATION;
use super::*;
use crate::code::{CodeService, Stop, service, started};
use crate::code_approvals::{CodeApprovals, CodeApprovalsEvent};

const NEXT_LOOK: Duration = Duration::from_millis(150);

/// Each look goes over the connection.
const NEXT_LOOK_REMOTE: Duration = Duration::from_millis(300);

const NO_FOLDER: &str = "Names can't be looked up: this computer names no folder for the copy of \
     the code that is read.";

pub(super) type Programs = BTreeMap<Language, PathBuf>;

/// The comparison that names were asked about in.
type About = (ComparisonId, SnapshotId, SnapshotId);

pub(super) struct CodeState {
    approvals: Entity<CodeApprovals>,
    _subscriptions: [Subscription; 2],
    about: Option<About>,
    pub(super) card: Option<Card>,
    pub(super) overlay: Option<Overlay>,
    pub(super) aside: Option<Aside>,
    pub(super) trail: Trail,
    /// Why nothing came of the last key or command, for the band.
    note: Option<String>,
}

/// One question about one name.
#[derive(Clone)]
pub(super) struct Asked {
    /// The comparison it was asked in.
    about: Option<About>,
    pub(super) pick: NamePick,
    /// Not where the name is defined, but where it is used.
    pub(super) uses: bool,
    /// The name is in the overlay's file, not in the diff.
    on_page: bool,
    pub(super) ground: Ground,
    spot: Spot,
    language: Language,
    pub(super) programs: Programs,
    /// The files whose uses are kept when there are more than are listed.
    first: Vec<String>,
}

pub(super) struct Card {
    asked: Asked,
    state: CardState,
    found: Vec<Definition>,
    notes: Vec<String>,
    _work: Option<Work>,
}

/// Ends with what waits for it, so an answer to an older question never comes.
pub(super) struct Work {
    _stop: Stop,
    _task: Task<()>,
}

impl Work {
    /// With what tells it that it is no longer waited for, for what blocks.
    pub(super) fn begin(
        cx: &mut Context<Proofread>,
        work: impl AsyncFnOnce(
            gpui_kit::WeakEntity<Proofread>,
            &mut gpui_kit::AsyncApp,
            Arc<AtomicBool>,
        ) + 'static,
    ) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        Self {
            _stop: Stop(Arc::clone(&stopped)),
            _task: cx.spawn(async move |this, cx| work(this, cx, stopped).await),
        }
    }
}

/// Where an answer is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum To {
    Card,
    Lookup,
}

pub(super) enum Step {
    /// The code may not be read yet.
    NotAllowed,
    Working(String),
    Failed(Failed),
    Done(Answer, Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Failed {
    pub(super) problem: String,
    /// Asking again may help.
    pub(super) retry: bool,
    /// Another program may help.
    pub(super) settings: bool,
}

impl Failed {
    fn of(problem: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            retry: true,
            settings: false,
        }
    }

    /// Another Proofread can do so while a list is open. Asking about the name
    /// anew asks for it.
    pub(super) fn taken_back() -> Self {
        Self {
            retry: false,
            ..Self::of("Servers may no longer read this repository's code.")
        }
    }

    pub(super) fn not_an_answer() -> Self {
        Self::of("The language server answered another question than was asked.")
    }
}

impl CodeState {
    pub(super) fn new(approvals: Entity<CodeApprovals>, cx: &mut Context<Proofread>) -> Self {
        let withdrawn = cx.subscribe(&approvals, |this, _, event, cx| {
            let CodeApprovalsEvent::Withdrawn(repository) = event;
            this.stop_reading_code(repository, cx);
        });
        // A window that is closing waits for what was allowed to be saved.
        let saved = cx.observe(&approvals, |this, _, cx| this.complete_deferred_close(cx));
        Self {
            approvals,
            _subscriptions: [withdrawn, saved],
            about: None,
            card: None,
            overlay: None,
            aside: None,
            trail: Trail::default(),
            note: None,
        }
    }

    pub(super) fn reload_approvals(&self, cx: &mut App) {
        self.approvals.update(cx, CodeApprovals::reload);
    }
}

pub(super) fn has_language(path: &str) -> bool {
    Language::of_path(path).is_some()
}

/// What reads the code of this language, as a reader would call it.
fn server_words(language: Language, programs: &Programs) -> String {
    let chosen = programs.get(&language).and_then(|it| it.file_name());
    if let Some(name) = chosen {
        return name.to_string_lossy().into_owned();
    }
    match language {
        Language::Rust => "rust-analyzer",
        Language::TypeScript => "a TypeScript language server",
        Language::Python => "a Python language server",
        Language::Go => "gopls",
    }
    .to_owned()
}

fn stage_words(stage: Stage, asked: &Asked) -> String {
    let language = asked.language;
    match stage {
        Stage::WritingFiles => format!("Writing the files of {}…", asked.ground.of_words()),
        Stage::Starting => format!("Starting {}…", server_words(language, &asked.programs)),
        Stage::Indexing(None) => format!("Indexing {}…", language.title()),
        Stage::Indexing(Some(percent)) => {
            format!("Indexing {}… {}%", language.title(), percent.min(100))
        }
        Stage::Asking => looking_up(asked),
    }
}

pub(super) fn looking_up(asked: &Asked) -> String {
    format!("Looking up {}…", asked.pick.name)
}

fn failed_with(failure: Failure, asked: &Asked, host: Option<&str>) -> Failed {
    match failure {
        Failure::NoServer { language, sought } => {
            let place = host.map_or_else(String::new, |host| format!(" on {host}"));
            let settings = is_server(&sought);
            let remedy = if settings {
                "Install it, or choose a program in Settings."
            } else {
                "Install it."
            };
            Failed {
                settings,
                ..Failed::of(format!(
                    "{sought} was not found{place}, and names in {} are looked up with it. \
                     {remedy}",
                    language.title()
                ))
            }
        }
        Failure::NoSandbox => no_sandbox(),
        Failure::Other(problem) => Failed {
            // With why the project's own was not used.
            settings: match problem.split_once(" was not found. ") {
                Some((sought, _)) => is_server(sought),
                None => asked.programs.contains_key(&asked.language),
            },
            ..Failed::of(problem)
        },
    }
}

/// What was found of it holds until Proofread closes.
fn no_sandbox() -> Failed {
    let why = if cfg!(target_os = "linux") {
        "bubblewrap was not found or is not allowed to run here. Start Proofread again once it \
         works."
    } else {
        "there is none here."
    };
    Failed {
        retry: false,
        ..Failed::of(format!(
            "Names in a pull request are only looked up in a sandbox, and {why}"
        ))
    }
}

impl Asked {
    fn question(&self, held: &Held) -> Ask {
        Ask {
            tree: Tree {
                repository: self.ground.repository.clone(),
                id: held.tree.clone(),
            },
            question: if self.uses {
                Question::Uses(self.spot.clone())
            } else {
                Question::Definition(self.spot.clone())
            },
            checkout: self.ground.checkout.clone(),
            programs: self.programs.clone(),
            isolation: self.ground.isolation,
            first: if self.uses {
                self.first.clone()
            } else {
                Vec::new()
            },
        }
    }

    pub(super) fn side(&self) -> Side {
        self.pick.side
    }
}

impl Proofread {
    pub(super) fn chosen_programs(&self, cx: &App) -> Programs {
        let preferences = self.preferences.read(cx);
        let chosen = Language::ALL.into_iter().filter_map(|language| {
            let program = preferences.get(&language_server(language.token()))?;
            Some((language, PathBuf::from(program)))
        });
        chosen.collect()
    }

    /// What was asked in another comparison, and shown of it, is gone with it.
    pub(super) fn follow_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let about = self.detail.read(cx).comparison().map(|comparison| {
            (
                comparison.id().clone(),
                comparison.original().id().clone(),
                comparison.modified().id().clone(),
            )
        });
        if self.code.about == about {
            return;
        }
        self.code.about = about;
        self.code.trail = Trail::default();
        self.code.note = None;
        self.code.aside = None;
        self.close_overlay(window, cx);
        self.close_card(cx);
        cx.notify();
    }

    /// Says why a key or a command did nothing.
    pub(super) fn say_of_code(&mut self, note: impl Into<String>, cx: &mut Context<Self>) {
        self.code.note = Some(note.into());
        cx.notify();
    }

    pub(super) fn quiet_code_note(&mut self, cx: &mut Context<Self>) {
        if self.code.note.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn render_code_note(&self, cx: &App) -> Option<AnyElement> {
        let note = self.code.note.clone()?;
        Some(
            div()
                .id("proofread-code-note")
                .role(Role::Status)
                .test_support()
                .aria_label(note.clone())
                .flex_shrink_0()
                .px(proofread_theme::INSET)
                .py_0p5()
                .bg(proofread_theme::look(cx).panel)
                .border_b_1()
                .border_color(cx.theme().border)
                .text_size(proofread_theme::SMALL)
                .text_color(cx.theme().muted_foreground)
                .child(note)
                .into_any_element(),
        )
    }

    /// Why no name can be asked about where the reviewer is.
    pub(super) fn names_unavailable(&self, cx: &App) -> Option<String> {
        if let Some(why) = self.code_unavailable(cx) {
            return Some(why);
        }
        let detail = self.detail.read(cx);
        if detail.comparison().is_none() {
            return Some("Choose a commit or open a review first.".to_owned());
        }
        // A line can be selected in another file than the one at the top.
        let at_hand = detail.place_at_hand(cx).map(|(path, _, _)| path);
        match at_hand.or_else(|| detail.selected_file_path()) {
            Some(path) => no_language(&path),
            None => Some("The comparison on screen has no changed files.".to_owned()),
        }
    }

    /// Asks about the name the reviewer is at, or lets one of the line be
    /// chosen.
    pub(super) fn ask_at_hand(&mut self, uses: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.quiet_code_note(cx);
        if let Some(why) = self.names_unavailable(cx) {
            return self.say_of_code(why, cx);
        }
        let is_asked = self
            .detail
            .update(cx, |detail, cx| detail.ask_of_name(uses, window, cx));
        if !is_asked {
            self.say_of_code(NO_NAME, cx);
        }
    }

    pub(super) fn on_name(
        &mut self,
        ask: &NameAsk,
        on_page: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ask {
            NameAsk::Definition(pick) => self.ask_about(pick, false, on_page, window, cx),
            NameAsk::Uses(pick) => self.ask_about(pick, true, on_page, window, cx),
            NameAsk::Allow => {
                let Some(asked) = self.code.card.as_ref().map(|card| card.asked.clone()) else {
                    return;
                };
                let Ground {
                    repository, name, ..
                } = &asked.ground;
                self.code
                    .approvals
                    .update(cx, |approvals, cx| approvals.allow(repository, name, cx));
                self.begin(asked, window, cx);
            }
            NameAsk::Retry => {
                if let Some(card) = &self.code.card {
                    let (pick, uses) = (card.asked.pick.clone(), card.asked.uses);
                    self.ask_about(&pick, uses, on_page, window, cx);
                }
            }
            NameAsk::OpenSettings => {
                self.open_settings(Some(CODE_NAVIGATION.into()), window, cx);
            }
            NameAsk::Choose(at) => {
                if let Some(Card {
                    state: CardState::Found { chosen, .. },
                    ..
                }) = &mut self.code.card
                {
                    *chosen = Some(*at);
                    self.draw_card(cx);
                }
            }
            NameAsk::GoTo => self.list_definitions(window, cx),
            NameAsk::CloseCard => self.close_card(cx),
        }
    }

    fn ask_about(
        &mut self,
        pick: &NamePick,
        uses: bool,
        on_page: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_code(window, cx);
        self.quiet_code_note(cx);
        let asked = service(cx)
            .ok_or_else(|| NO_FOLDER.to_owned())
            .and_then(|service| self.question_about(pick, uses, on_page, &service, cx));
        match asked {
            Ok(asked) => self.begin(asked, window, cx),
            // There is nothing to hold a card against without its ground.
            Err(problem) => self.say_of_code(problem, cx),
        }
    }

    fn question_about(
        &self,
        pick: &NamePick,
        uses: bool,
        on_page: bool,
        service: &CodeService,
        cx: &App,
    ) -> Result<Asked, String> {
        let (side, path) = if on_page {
            self.file_on_page()
                .ok_or("This file is no longer on screen.")?
        } else {
            (pick.side, self.path_in_tree(&pick.path, pick.side, cx)?)
        };
        let language = Language::of_path(&path)
            .ok_or_else(|| no_language(&path).unwrap_or_else(|| "Unknown file.".to_owned()))?;
        Ok(Asked {
            about: self.code.about.clone(),
            pick: NamePick {
                side,
                ..pick.clone()
            },
            uses,
            on_page,
            ground: self.ground(side, service, cx)?,
            spot: Spot {
                path,
                line: pick.line,
                column: pick.bytes.start,
            },
            language,
            programs: self.chosen_programs(cx),
            first: self.changed_paths(side, cx),
        })
    }

    fn begin(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        let approvals = self.code.approvals.read(cx);
        let is_allowed = approvals.is_allowed(&asked.ground.repository);
        let Some(service) = service(cx) else {
            return self.say_of_code(NO_FOLDER, cx);
        };
        if is_allowed && asked.uses {
            let definitions = self.definitions_on_card(&asked, cx);
            return self.look_up(Lookup::of(asked, definitions), window, cx);
        }
        let (state, work) = if !is_allowed && asked.ground.is_held() {
            (asking_to_allow(&asked), None)
        } else {
            let work = self.work_on(&asked, To::Card, service, cx);
            (CardState::Working(looking_up(&asked)), Some(work))
        };
        self.code.card = Some(Card {
            asked,
            state,
            found: Vec::new(),
            notes: Vec::new(),
            _work: work,
        });
        self.draw_card(cx);
    }

    pub(super) fn work_on(
        &self,
        asked: &Asked,
        to: To,
        service: CodeService,
        cx: &mut Context<Self>,
    ) -> Work {
        let asked = asked.clone();
        Work::begin(cx, async move |this, cx, stopped| {
            let say = |step: Step, cx: &mut gpui_kit::AsyncApp| {
                this.update(cx, |this, cx| match to {
                    To::Card => this.take_card_step(step, cx),
                    To::Lookup => this.take_lookup_step(step, cx),
                })
                .ok()
            };
            let failed = |problem: String| Step::Failed(Failed::of(problem));
            if asked.ground.isolation == Isolation::Required {
                let languages = service.languages.clone();
                let look = cx.background_spawn(async move { languages.has_sandbox() });
                if !look.await {
                    say(Step::Failed(no_sandbox()), cx);
                    return;
                }
            }
            let ground = asked.ground.clone();
            let looked = cx.background_spawn(async move { ground.look() }).await;
            let held: Option<Held> = match looked {
                Ok(held) => held,
                Err(problem) => {
                    say(failed(problem), cx);
                    return;
                }
            };
            let allowed = this.update(cx, |this, cx| {
                let approvals = this.code.approvals.read(cx);
                approvals.is_allowed(&asked.ground.repository)
            });
            if !allowed.unwrap_or(false) {
                say(Step::NotAllowed, cx);
                return;
            }
            let held = match held {
                Some(held) => held,
                None => {
                    let words = "Fetching the pull request's files…".to_owned();
                    say(Step::Working(words), cx);
                    let (ground, service) = (asked.ground.clone(), service.clone());
                    let fetched = cx
                        .background_spawn(async move { ground.fetch(&service, &stopped) })
                        .await;
                    match fetched {
                        Ok(held) => held,
                        Err(problem) => {
                            say(failed(problem), cx);
                            return;
                        }
                    }
                }
            };
            let languages = &service.languages;
            let mut shown = None;
            let step = follow(languages, &held, &asked, cx, |it, cx| {
                let words = stage_words(it, &asked);
                if shown.as_ref() != Some(&words) {
                    shown = Some(words.clone());
                    say(Step::Working(words), cx);
                }
            })
            .await;
            say(step, cx);
        })
    }

    fn take_card_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some(card) = &mut self.code.card else {
            return;
        };
        let state = match step {
            Step::NotAllowed => asking_to_allow(&card.asked),
            Step::Working(words) => CardState::Working(words),
            Step::Failed(failed) => failed_state(failed),
            Step::Done(Answer::Definitions(found), notes) => {
                let asked = card.asked.clone();
                let state = self.found_state(&asked, &found, notes.clone(), cx);
                if let Some(card) = &mut self.code.card {
                    (card.found, card.notes) = (found, notes);
                }
                state
            }
            Step::Done(Answer::Uses { .. }, _) => failed_state(Failed::not_an_answer()),
        };
        if let Some(card) = &mut self.code.card {
            card.state = state;
        }
        self.draw_card(cx);
    }

    fn found_state(
        &self,
        asked: &Asked,
        found: &[Definition],
        notes: Vec<String>,
        cx: &App,
    ) -> CardState {
        if found.is_empty() && notes.is_empty() {
            return CardState::Nothing;
        }
        let side = asked.side();
        let definitions: Vec<CardDefinition> = found
            .iter()
            .map(|definition| {
                let Found { source, line, .. } = &definition.found;
                let (path, revision) = match source {
                    Source::Tree(path) => (self.shown_path(path), asked.ground.revision.clone()),
                    Source::Outside { label, .. } => (label.clone(), None),
                };
                CardDefinition {
                    path,
                    line: *line,
                    revision,
                    is_changed_here: self.is_changed(&definition.found, side, cx),
                    first_line: definition.first_line,
                    excerpt: definition.excerpt.clone(),
                }
            })
            .collect();
        CardState::Found {
            chosen: (definitions.len() == 1).then_some(0),
            definitions,
            notes,
        }
    }

    /// Whether the review changes the very line that was found.
    pub(super) fn is_changed(&self, found: &Found, side: Side, cx: &App) -> bool {
        let Source::Tree(path) = &found.source else {
            return false;
        };
        let file = self.changed_file(side, path, cx);
        file.is_some_and(|file| self.detail.read(cx).changes_line(&file, side, found.line))
    }

    /// What the card has found of this name, as the overlay lists it.
    fn definitions_on_card(&self, asked: &Asked, cx: &App) -> Option<Listing> {
        let card = self.code.card.as_ref()?;
        let CardState::Found { chosen, .. } = &card.state else {
            return None;
        };
        if card.asked.pick != asked.pick {
            return None;
        }
        let found: Vec<Found> = card.found.iter().map(|it| it.found.clone()).collect();
        let chosen = chosen.and_then(|at| found.get(at)).cloned();
        let listing = self.list_found(found, asked.side(), 0, card.notes.clone(), cx);
        Some(match chosen {
            Some(chosen) => listing.at(&chosen),
            None => listing,
        })
    }

    fn list_definitions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = &self.code.card else {
            return;
        };
        let asked = Asked {
            uses: false,
            ..card.asked.clone()
        };
        let definitions = self.definitions_on_card(&asked, cx);
        self.look_up(Lookup::of(asked, definitions), window, cx);
    }

    fn draw_card(&mut self, cx: &mut Context<Self>) {
        let (mut on_diff, mut on_page) = (None, None);
        if let Some(Card { asked, state, .. }) = &self.code.card {
            let state = state.clone();
            let pick = asked.pick.clone();
            if asked.on_page {
                // All the page's lines are on the one side it has.
                let side = Side::Modified;
                let pick = NamePick { side, ..pick };
                on_page = Some(CodeCard { pick, state });
            } else {
                on_diff = Some(CodeCard { pick, state });
            }
        }
        if let Some(page) = self.page() {
            page.update(cx, |page, cx| page.set_code_card(on_page, cx));
        }
        self.detail
            .update(cx, |detail, cx| detail.set_code_card(on_diff, cx));
        cx.notify();
    }

    pub(super) fn close_card(&mut self, cx: &mut Context<Self>) {
        if self.code.card.take().is_some() {
            self.draw_card(cx);
        }
    }

    /// The reviewer took back that this repository's code may be read.
    fn stop_reading_code(&mut self, repository: &str, cx: &mut Context<Self>) {
        if let Some(languages) = started(cx) {
            let host = self.local.read(cx).host().clone();
            let (repository, own) = (repository.to_owned(), languages.clone());
            // On another computer it waits for the connection.
            cx.background_spawn(async move {
                host.stop_languages(&languages, &repository);
                own.stop(&repository);
            })
            .detach();
        }
        let is_of = |asked: &Asked| asked.ground.repository == repository;
        if self.code.card.as_ref().is_some_and(|it| is_of(&it.asked)) {
            self.close_card(cx);
        }
        self.code
            .trail
            .forget_lookups(|lookup| is_of(lookup.asked()));
    }

    /// Whether what was asked is still about the review on screen, and allowed.
    pub(super) fn is_still_asked_here(&self, asked: &Asked, cx: &App) -> bool {
        let approvals = self.code.approvals.read(cx);
        self.code.about == asked.about && approvals.is_allowed(&asked.ground.repository)
    }

    /// Another program was chosen, which may be what was missing.
    pub(super) fn ask_again_with_other_programs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let programs = self.chosen_programs(cx);
        if let Some(Card {
            asked,
            state: CardState::Failed { settings: true, .. },
            ..
        }) = &self.code.card
            && asked.programs != programs
        {
            let asked = Asked {
                programs,
                ..asked.clone()
            };
            self.begin(asked, window, cx);
        }
    }
}

pub(super) const NO_NAME: &str =
    "There is no name on this line to look up. Click one, or select its line first.";

fn failed_state(failed: Failed) -> CardState {
    let Failed {
        problem,
        retry,
        settings,
    } = failed;
    CardState::Failed {
        problem,
        retry,
        settings,
    }
}

fn asking_to_allow(asked: &Asked) -> CardState {
    let server = server_words(asked.language, &asked.programs);
    CardState::AskToAllow {
        repository: asked.ground.name.clone(),
        words: asked.ground.asking_words(&server),
        server,
    }
}

/// Why no name in the file at this path is known, if so.
pub(super) fn no_language(path: &str) -> Option<String> {
    (!has_language(path)).then(|| {
        "Names are looked up in Rust, TypeScript, JavaScript, Python and Go. This file is in \
         none of them."
            .to_owned()
    })
}

/// Asks until there is an answer or a failure.
async fn follow(
    languages: &Languages,
    held: &Held,
    asked: &Asked,
    cx: &mut gpui_kit::AsyncApp,
    mut working: impl FnMut(Stage, &mut gpui_kit::AsyncApp),
) -> Step {
    let wait = if held.host.is_remote() {
        NEXT_LOOK_REMOTE
    } else {
        NEXT_LOOK
    };
    let ask = asked.question(held);
    loop {
        let (languages, held, ask) = (languages.clone(), held.clone(), ask.clone());
        let host = held.host.alias().map(|alias| alias.as_str().to_owned());
        let progress = cx
            .background_spawn(async move { held.host.ask_language(&languages, &held.path, &ask) })
            .await;
        match progress {
            Ok(Progress::Working(stage)) => working(stage, cx),
            Ok(Progress::Done { answer, notes }) => return Step::Done(answer, notes),
            Ok(Progress::Failed(failure)) => {
                return Step::Failed(failed_with(failure, asked, host.as_deref()));
            }
            Err(problem) => return Step::Failed(Failed::of(problem.message())),
        }
        cx.background_executor().timer(wait).await;
    }
}
