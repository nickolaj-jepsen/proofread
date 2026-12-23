//! Asking about the names in code: who may answer, how far the answer is, and
//! the card under the name's line. Where the reviewer goes from there is
//! [`super::code_places`]'s.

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
use super::code_places::{Page, Place, Trail};
use super::settings_code::CODE_NAVIGATION;
use super::uses_tab::Uses;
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
    card: Option<Card>,
    pub(super) uses: Option<Uses>,
    pub(super) page: Page,
    pub(super) trail: Trail,
    /// Why nothing came of the last key or command, for the band.
    note: Option<String>,
}

/// One question about one name.
#[derive(Clone)]
pub(super) struct Asked {
    pub(super) pick: NamePick,
    /// Not where the name is defined, but where it is used.
    pub(super) uses: bool,
    /// The name is on the page that covers the diff.
    on_page: bool,
    pub(super) ground: Ground,
    spot: Spot,
    language: Language,
    programs: Programs,
    /// The files whose uses are kept when there are more than are listed.
    first: Vec<String>,
}

struct Card {
    asked: Asked,
    state: CardState,
    found: Vec<Definition>,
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

enum Step {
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
            uses: None,
            page: Page::default(),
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

fn looking_up(asked: &Asked) -> String {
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
    fn question(&self, uses: bool, held: &Held) -> Ask {
        Ask {
            tree: Tree {
                repository: self.ground.repository.clone(),
                id: held.tree.clone(),
            },
            question: if uses {
                Question::Uses(self.spot.clone())
            } else {
                Question::Definition(self.spot.clone())
            },
            checkout: self.ground.checkout.clone(),
            programs: self.programs.clone(),
            isolation: self.ground.isolation,
            first: if uses { self.first.clone() } else { Vec::new() },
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
        let page_has_keyboard =
            self.code.page.shown().is_some() && self.detail_focus.contains_focused(window, cx);
        self.code.page.forget();
        self.close_card(cx);
        self.close_uses(cx);
        if page_has_keyboard {
            // The next comparison can still be on its way, and no diff drawn.
            self.detail_focus.focus(window, cx);
        }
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
        if let Some(place) = self.code.page.place() {
            return match place {
                Place::Outside { .. } => Some(
                    "Names in a file outside the repository can't be looked up. Go back to one \
                     of the review."
                        .to_owned(),
                ),
                Place::File { path, .. } | Place::Diff { path, .. } => no_language(path),
            };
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
        let is_asked = match self.code.page.shown() {
            Some(page) => page.update(cx, |page, cx| page.ask_of_name(uses, window, cx)),
            None => self
                .detail
                .update(cx, |detail, cx| detail.ask_of_name(uses, window, cx)),
        };
        if !is_asked {
            self.say_of_code(
                "There is no name on this line to look up. Click one, or select its line first.",
                cx,
            );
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
            NameAsk::GoTo => self.go_to_definition(window, cx),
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
        let (side, path) = match self.code.page.place().filter(|_| on_page) {
            Some(Place::File { side, path, .. }) => (*side, path.clone()),
            Some(_) => return Err("This file is no longer on screen.".to_owned()),
            None => (pick.side, self.path_in_tree(&pick.path, pick.side, cx)?),
        };
        let language = Language::of_path(&path)
            .ok_or_else(|| no_language(&path).unwrap_or_else(|| "Unknown file.".to_owned()))?;
        Ok(Asked {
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
            first: if uses {
                self.changed_paths(side, cx)
            } else {
                Vec::new()
            },
        })
    }

    fn begin(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        let approvals = self.code.approvals.read(cx);
        let is_allowed = approvals.is_allowed(&asked.ground.repository);
        let Some(service) = service(cx) else {
            return self.say_of_code(NO_FOLDER, cx);
        };
        if is_allowed && asked.uses {
            let defined = self.known_definition(&asked);
            self.close_card(cx);
            let work = self.work_on(&asked, service, cx);
            return self.open_uses(asked, work, defined, window, cx);
        }
        let (state, work) = if !is_allowed && asked.ground.is_held() {
            (asking_to_allow(&asked), None)
        } else {
            let work = self.work_on(&asked, service, cx);
            (CardState::Working(looking_up(&asked)), Some(work))
        };
        self.code.card = Some(Card {
            asked,
            state,
            found: Vec::new(),
            _work: work,
        });
        self.draw_card(cx);
    }

    fn work_on(&self, asked: &Asked, service: CodeService, cx: &mut Context<Self>) -> Work {
        let (asked, uses) = (asked.clone(), asked.uses);
        Work::begin(cx, async move |this, cx, stopped| {
            let say = |step: Step, cx: &mut gpui_kit::AsyncApp| {
                this.update(cx, |this, cx| this.take_step(uses, step, cx))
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
            let step = follow(languages, &held, &asked, uses, cx, |it, cx| {
                let words = stage_words(it, &asked);
                if shown.as_ref() != Some(&words) {
                    shown = Some(words.clone());
                    say(Step::Working(words), cx);
                }
            })
            .await;
            let is_answered = matches!(step, Step::Done(..));
            say(step, cx);
            if uses && is_answered {
                // The server is there now, so this takes a moment only.
                if let Step::Done(Answer::Definitions(found), _) =
                    follow(languages, &held, &asked, false, cx, |_, _| {}).await
                {
                    this.update(cx, |this, cx| this.take_defined(&found, cx))
                        .ok();
                }
            }
        })
    }

    fn take_step(&mut self, uses: bool, step: Step, cx: &mut Context<Self>) {
        if uses && self.code.card.as_ref().is_none_or(|card| !card.asked.uses) {
            return match step {
                Step::Working(words) => self.uses_working(words, cx),
                Step::Failed(failed) => self.uses_failed(failed, cx),
                Step::Done(Answer::Uses { uses, left_out }, notes) => {
                    self.uses_found(uses, left_out, notes, cx);
                }
                Step::Done(Answer::Definitions(_), _) => {
                    self.uses_failed(Failed::of(NOT_AN_ANSWER), cx);
                }
                // It was taken back in the meantime.
                Step::NotAllowed => self.close_uses(cx),
            };
        }
        let Some(card) = &mut self.code.card else {
            return;
        };
        let state = match step {
            Step::NotAllowed => asking_to_allow(&card.asked),
            Step::Working(words) => CardState::Working(words),
            Step::Failed(failed) => failed_state(failed),
            Step::Done(Answer::Definitions(found), notes) => {
                let asked = card.asked.clone();
                let state = self.found_state(&asked, &found, notes, cx);
                if let Some(card) = &mut self.code.card {
                    card.found = found;
                }
                state
            }
            Step::Done(Answer::Uses { .. }, _) => failed_state(Failed::of(NOT_AN_ANSWER)),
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

    /// The definition that is known of this name, for the list of its uses.
    fn known_definition(&self, asked: &Asked) -> Option<Found> {
        let card = self.code.card.as_ref()?;
        let [only] = card.found.as_slice() else {
            return None;
        };
        (card.asked.pick == asked.pick).then(|| only.found.clone())
    }

    fn go_to_definition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.code.card.as_ref().and_then(|card| {
            let CardState::Found { chosen, .. } = &card.state else {
                return None;
            };
            let found = &card.found.get(chosen.unwrap_or(0))?.found;
            Some((found.clone(), card.asked.side()))
        });
        if let Some((found, side)) = target {
            let place = self.place_of(&found, side, cx);
            self.go_to(place, window, cx);
        }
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
        if let Some(page) = self.code.page.shown() {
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
        if self.code.uses.as_ref().is_some_and(|it| is_of(it.asked())) {
            self.close_uses(cx);
        }
    }

    /// Another program was chosen, which may be what was missing.
    pub(super) fn ask_again_with_other_programs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let programs = self.chosen_programs(cx);
        let is_card = self.code.card.is_some();
        let failed = match (&self.code.card, &self.code.uses) {
            (
                Some(Card {
                    asked,
                    state: CardState::Failed { settings: true, .. },
                    ..
                }),
                _,
            ) => Some(asked),
            (None, Some(uses)) if uses.lacks_a_server() => Some(uses.asked()),
            _ => None,
        };
        if let Some(asked) = failed
            && asked.programs != programs
        {
            let asked = Asked {
                programs,
                ..asked.clone()
            };
            if is_card {
                return self.begin(asked, window, cx);
            }
            // Where the list stands, or behind what has taken its place.
            if let Some(service) = service(cx) {
                let words = looking_up(&asked);
                let work = self.work_on(&asked, service, cx);
                self.uses_begun_again(asked, work, words, cx);
            }
        }
    }

    pub(super) fn ask_for_uses_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(uses) = &self.code.uses else {
            return;
        };
        let asked = Asked {
            programs: self.chosen_programs(cx),
            ..uses.asked().clone()
        };
        self.begin(asked, window, cx);
    }
}

const NOT_AN_ANSWER: &str = "The language server answered another question than was asked.";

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
fn no_language(path: &str) -> Option<String> {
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
    uses: bool,
    cx: &mut gpui_kit::AsyncApp,
    mut working: impl FnMut(Stage, &mut gpui_kit::AsyncApp),
) -> Step {
    let wait = if held.host.is_remote() {
        NEXT_LOOK_REMOTE
    } else {
        NEXT_LOOK
    };
    let ask = asked.question(uses, held);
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
