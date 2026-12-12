//! Writing a finding in the composer: opening it under a line, a file's header
//! or in the strip above the diff, keeping what is typed with the draft, and
//! what saving, closing and discarding do.
//!
//! The composer is an editor in the diff, not a dialog. Esc closes it and keeps
//! the words, which are held with the draft by the place they were written at
//! and offered again when a composer opens there; only Discard removes them.
//! Closing the window keeps them too, so it never has to ask.

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::{Focusable as _, Subscription};
use proofread_review::{
    ComparisonContext, ComposerPlace, DraftError, FileId, FindingId, FindingTarget, Shown,
};
use proofread_ui_findings::words as finding_words;

use super::*;
use crate::findings::SaveFindingError;
use proofread_ui_reader::composer::{ComposerView, Scope, Site, Switch};
use proofread_ui_reader::pick::LinePick;

/// What the composer is writing.
pub(super) enum Purpose {
    /// A new finding. Its scope can change, and the line and the file it last
    /// had are kept so switching back finds them.
    New {
        scope: Scope,
        line: Option<LinePick>,
        file: Option<(FileId, String)>,
    },
    /// New words for a finding that is kept already. A suggestion from a
    /// plugin's action says so above the words, so it is never mistaken for the
    /// reviewer's own.
    Rewrite {
        id: FindingId,
        suggestion: Option<String>,
    },
}

/// Why the words in the composer stayed in the editor instead of reaching the
/// draft.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WordsNotKept;

/// The composer of one finding, while it is open.
pub(super) struct Composer {
    input: Entity<TextareaState>,
    purpose: Purpose,
    problem: Option<String>,
    _subscription: Subscription,
}

impl Proofread {
    /// Whether a composer is open. A review update, the finish panel and every
    /// other thing that must not take words from under the reviewer's hands asks
    /// this.
    pub(crate) fn composer_open(&self) -> bool {
        self.review.composer.is_some()
    }

    /// Where the open composer's words are kept in the draft.
    pub(super) fn composer_place(&self) -> Option<ComposerPlace> {
        match &self.review.composer.as_ref()?.purpose {
            Purpose::Rewrite { id, .. } => Some(ComposerPlace::Finding(id.clone())),
            Purpose::New { scope, line, file } => match scope {
                Scope::Line => line.as_ref().map(line_place),
                Scope::File => file
                    .as_ref()
                    .map(|(_, path)| ComposerPlace::File { path: path.clone() }),
                Scope::Change => Some(ComposerPlace::Change),
            },
        }
    }

    /// Open the composer for a finding of this scope.
    ///
    /// A line is the one given, or the one selected in the diff; with none
    /// selected the first line of the change the reviewer is on is selected
    /// first. A composer that is open already is the one that gets the keyboard.
    pub(super) fn compose(
        &mut self,
        scope: Scope,
        pick: Option<LinePick>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_open() {
            self.focus_composer(window, cx);
            return;
        }
        let Some(_) = self.writing_context(cx) else {
            return;
        };
        self.review.findings.clear_notice();
        let (line, file) = match scope {
            Scope::Change => (None, None),
            Scope::File | Scope::Line => {
                let chosen = pick
                    .clone()
                    .or_else(|| self.detail.read(cx).selected_line(cx));
                let chosen = match chosen {
                    Some(pick) => Some(pick),
                    None if scope == Scope::Line => {
                        // No line is chosen yet: take the first line of the
                        // change the reviewer is on, and write on it.
                        let first = self
                            .detail
                            .update(cx, |detail, cx| detail.select_current_line(window, cx));
                        if first.is_none() {
                            self.review.findings.say(
                                "This file has no changed line to select. Click a line number \
                                 to choose one, or write the finding on the file.",
                            );
                            cx.notify();
                            return;
                        }
                        first
                    }
                    None => None,
                };
                let file = self.file_of(scope, chosen.as_ref(), cx);
                if scope == Scope::File && file.is_none() {
                    self.review.findings.say("Choose a file first.");
                    cx.notify();
                    return;
                }
                (chosen, file)
            }
        };
        if scope == Scope::Line
            && line
                .as_ref()
                .and_then(|pick| self.line_target(pick, cx))
                .is_none()
        {
            self.review
                .findings
                .say("That line has no text to write a finding on. Write one on the file instead.");
            cx.notify();
            return;
        }
        let purpose = Purpose::New { scope, line, file };
        self.open_composer(purpose, None, window, cx);
    }

    /// The file a finding of `scope` is about: the file of the chosen line, or
    /// the file the reading position is on.
    fn file_of(&self, scope: Scope, pick: Option<&LinePick>, cx: &App) -> Option<(FileId, String)> {
        let detail = self.detail.read(cx);
        let (id, path) = match (scope, pick) {
            (_, Some(pick)) => (detail.file_at_path(&pick.path)?, pick.path.clone()),
            _ => (detail.selected_file_id()?, detail.selected_file_path()?),
        };
        Some((id, path))
    }

    /// What a finding on this line would be written on, when the line has text.
    fn line_target(&self, pick: &LinePick, cx: &App) -> Option<FindingTarget> {
        let detail = self.detail.read(cx);
        let file = detail.file_at_path(&pick.path)?;
        FindingTarget::line(detail.comparison()?, &file, pick.side, pick.line)
    }

    /// Edit an existing finding in the composer, at its own place.
    pub(super) fn edit_finding(
        &mut self,
        id: &FindingId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rewrite_finding(id, None, None, window, cx);
    }

    /// `e`: edit the finding under the cursor, which is the finding drawn under
    /// the selected line.
    ///
    /// With no line selected, no finding on it, or more than one, nothing is
    /// edited and the notice says why: a guess would put the reviewer's hands in
    /// the wrong finding. On a commit, which has no findings, it does nothing.
    pub(super) fn edit_finding_under_cursor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.review.findings.scope().is_none() {
            return;
        }
        if self.composer_open() {
            self.focus_composer(window, cx);
            return;
        }
        let detail = self.detail.read(cx);
        let line = detail.selected_line(cx);
        let here = detail.findings_at_selected_line(cx);
        let words = match (&line, here.as_slice()) {
            (None, _) => Some(
                "No line is selected. Move to a line with Up and Down: e edits the finding \
                 under it."
                    .to_owned(),
            ),
            (Some(_), []) => Some(
                "There is no finding on the selected line. c writes one; a finding on the \
                 file or the whole change is edited with its card's Edit control."
                    .to_owned(),
            ),
            (Some(_), [only]) => {
                let id = only.id().clone();
                self.edit_finding(&id, window, cx);
                return;
            }
            (Some(_), many) => Some(format!(
                "{} findings are on the selected line. Use the Edit control on the card of \
                 the one to change.",
                many.len()
            )),
        };
        if let Some(words) = words {
            self.review.findings.say(words);
            cx.notify();
        }
    }

    /// Open the composer on an existing finding's words (or `text`, which a
    /// plugin suggested, said so by `suggestion`).
    pub(super) fn rewrite_finding(
        &mut self,
        id: &FindingId,
        text: Option<String>,
        suggestion: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_open() {
            self.focus_composer(window, cx);
            return;
        }
        let Some(finding) = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.finding(id))
            .cloned()
        else {
            return;
        };
        self.review.findings.clear_notice();
        // The finding is shown where it is, so the composer opens under it.
        self.detail
            .update(cx, |detail, cx| detail.reveal_finding(&finding, cx));
        self.open_composer(
            Purpose::Rewrite {
                id: id.clone(),
                suggestion,
            },
            text,
            window,
            cx,
        );
    }

    /// Whether the words kept for a finding wait to be taken up again.
    pub(super) fn has_waiting_words(&self, id: &FindingId) -> bool {
        self.review
            .findings
            .unsaved(&ComposerPlace::Finding(id.clone()))
            .is_some()
    }

    /// Make the composer, give it the words kept for its place (or `text`), put
    /// it where the reviewer can see it and give it the keyboard.
    fn open_composer(
        &mut self,
        purpose: Purpose,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = "What did you notice? A question, a note or a defect.";
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            match event {
                // Ctrl+Enter saves; plain Enter is a new line.
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.save_composer(window, cx),
                InputEvent::Change => {
                    this.hold_composer_text(cx);
                }
                _ => {}
            }
        });
        self.review.composer = Some(Composer {
            input: input.clone(),
            purpose,
            problem: None,
            _subscription: subscription,
        });
        let words = text
            .or_else(|| {
                let place = self.composer_place()?;
                self.review.findings.unsaved(&place).map(str::to_owned)
            })
            .or_else(|| match &self.review.composer.as_ref()?.purpose {
                Purpose::Rewrite { id, .. } => self
                    .review
                    .findings
                    .draft()?
                    .finding(id)
                    .map(|finding| finding.text().to_owned()),
                Purpose::New { .. } => None,
            });
        if let Some(words) = words {
            put_words(&input, words, window, cx);
        }
        self.show_composer(window, cx);
    }

    /// Put the composer in the diff where it belongs and the keyboard in it.
    fn show_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_composer(cx);
        if let Some(site) = self.composer_site(cx) {
            self.detail
                .update(cx, |detail, cx| detail.make_room_for(&site, cx));
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub(super) fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(composer) = &self.review.composer {
            composer.input.read(cx).focus_handle(cx).focus(window, cx);
            // The composer may not be on screen yet, and the window lets go of a
            // keyboard held by what is not drawn: the detail puts it back.
            self.detail
                .update(cx, |detail, _| detail.expect_keyboard_in_composer());
        }
    }

    /// Put the keyboard back in an open composer after a navigation that could
    /// not leave the review.
    ///
    /// A row chosen by pointer moved the keyboard to that row before the words
    /// could be kept; the editor still holds the reviewer's text, so the next
    /// key typed belongs there. The window is taken from the application at the
    /// end of the update, since the callers that refuse are not all given one.
    pub(super) fn refocus_editor(&mut self, cx: &mut Context<Self>) {
        if !self.composer_open() {
            return;
        }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(window) = cx.active_window() else {
                return;
            };
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| this.focus_composer(window, cx))
                    .ok();
            });
        });
    }

    /// Where the open composer is drawn. A finding whose file is not in the
    /// review any more has no line or header to sit under, so its composer sits
    /// in the strip above the diff, where it is always on screen.
    fn composer_site(&self, cx: &App) -> Option<Site> {
        let in_review = |path: &str| self.detail.read(cx).file_at_path(path).is_some();
        match &self.review.composer.as_ref()?.purpose {
            Purpose::New { scope, line, file } => match scope {
                Scope::Line => line.clone().map(Site::Line),
                Scope::File => file.as_ref().map(|(_, path)| Site::File(path.clone())),
                Scope::Change => Some(Site::Change),
            },
            Purpose::Rewrite { id, .. } => {
                let finding = self.review.findings.draft()?.finding(id)?;
                Some(match finding.shown() {
                    Shown::Line(file, line) if in_review(file.path()) => Site::Line(LinePick {
                        path: file.path().to_owned(),
                        side: line.side(),
                        line: line.line(),
                    }),
                    Shown::File(file) | Shown::Unmatched(Some(file)) if in_review(file.path()) => {
                        Site::File(file.path().to_owned())
                    }
                    _ => Site::Change,
                })
            }
        }
    }

    /// Hand the detail region what it draws of the open composer, or nothing.
    pub(super) fn push_composer(&mut self, cx: &mut Context<Self>) {
        let view = self.composer_view(cx);
        self.detail
            .update(cx, |detail, cx| detail.set_composer(view, cx));
    }

    fn composer_view(&self, cx: &App) -> Option<ComposerView> {
        let composer = self.review.composer.as_ref()?;
        let site = self.composer_site(cx)?;
        let own = self.composer_place();
        let waiting_at = |place: ComposerPlace| {
            Some(&place) != own.as_ref() && self.review.findings.unsaved(&place).is_some()
        };
        let (heading, switch, place, quoted, suggestion) = match &composer.purpose {
            Purpose::New { scope, line, file } => {
                let mut waiting = Vec::new();
                if let Some(pick) = line
                    && waiting_at(line_place(pick))
                {
                    waiting.push(Scope::Line);
                }
                if let Some((_, path)) = file
                    && waiting_at(ComposerPlace::File { path: path.clone() })
                {
                    waiting.push(Scope::File);
                }
                if waiting_at(ComposerPlace::Change) {
                    waiting.push(Scope::Change);
                }
                let line_name = self
                    .line_choice(line.as_ref(), cx)
                    .map(|pick| format!("Line {}", pick.line));
                let quoted = (*scope == Scope::Line)
                    .then(|| {
                        let pick = line.as_ref()?;
                        match self.line_target(pick, cx)? {
                            FindingTarget::Line(_, context) => Some(context.text().to_owned()),
                            _ => None,
                        }
                    })
                    .flatten();
                (
                    "New finding".to_owned(),
                    Some((
                        Switch {
                            scope: *scope,
                            line: line_name,
                        },
                        waiting,
                    )),
                    None,
                    quoted,
                    None,
                )
            }
            Purpose::Rewrite { id, suggestion } => {
                let finding = self.review.findings.draft()?.finding(id)?;
                let quoted = match finding.shown() {
                    Shown::Line(_, line) => Some(line.text().to_owned()),
                    _ => None,
                };
                (
                    "Edit finding".to_owned(),
                    None,
                    Some(finding_words::place(finding)),
                    quoted,
                    suggestion.clone(),
                )
            }
        };
        let (switch, waiting) = match switch {
            Some((switch, waiting)) => (Some(switch), waiting),
            None => (None, Vec::new()),
        };
        Some(ComposerView {
            input: composer.input.clone(),
            heading,
            site,
            switch,
            place,
            quoted,
            suggestion,
            problem: composer.problem.clone(),
            waiting,
        })
    }

    /// The line a "Line" segment would write on: the one the composer last had,
    /// or the one selected in the diff now.
    fn line_choice(&self, line: Option<&LinePick>, cx: &App) -> Option<LinePick> {
        line.cloned()
            .or_else(|| self.detail.read(cx).selected_line(cx))
    }

    /// The words in the open composer changed: keep them with the draft, in
    /// memory. They reach this device when the composer closes or the window
    /// does. Returns whether every word was held: words too long for a finding,
    /// or for the places a draft keeps, stay in the editor and nothing older is
    /// put in their place.
    fn hold_composer_text(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(place), Some(composer)) = (self.composer_place(), &mut self.review.composer)
        else {
            return true;
        };
        let text = composer.input.read(cx).value().to_string();
        let had_problem = composer.problem.take().is_some();
        let held = match self.review.findings.hold_unsaved(place, &text) {
            Err(error) => {
                let words = match error {
                    DraftError::TooLong => "These words are too long to keep.",
                    DraftError::Full => "This draft keeps words for as many places as it can.",
                    _ => "These words could not be kept.",
                };
                if let Some(composer) = &mut self.review.composer {
                    composer.problem = Some(words.to_owned());
                }
                self.push_composer(cx);
                false
            }
            Ok(()) => {
                if had_problem {
                    self.push_composer(cx);
                }
                true
            }
        };
        self.push_waiting(cx);
        held
    }

    /// Change what the open composer's finding is about. The words typed go with
    /// it: they are kept at the new place and no longer at the old one. Words
    /// already waiting at the new place stay, with the typed ones after them.
    pub(super) fn switch_composer_scope(
        &mut self,
        to: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(old) = self.composer_place() else {
            return;
        };
        let (line, file) = match self.review.composer.as_ref().map(|c| &c.purpose) {
            Some(Purpose::New { line, file, .. }) => (line.clone(), file.clone()),
            _ => return,
        };
        let chosen = self.line_choice(line.as_ref(), cx);
        let (line, file) = match to {
            Scope::Change => (line, file),
            Scope::Line => {
                let Some(pick) = chosen.filter(|pick| self.line_target(pick, cx).is_some()) else {
                    self.problem_in_composer(
                        "There is no line to write on: select one in the diff first.",
                        cx,
                    );
                    return;
                };
                let file = file.or_else(|| self.file_of(Scope::Line, Some(&pick), cx));
                (Some(pick), file)
            }
            Scope::File => {
                let found = file
                    .clone()
                    .or_else(|| self.file_of(Scope::File, chosen.as_ref(), cx));
                let Some(found) = found else {
                    self.problem_in_composer("There is no file to write on.", cx);
                    return;
                };
                (line, Some(found))
            }
        };
        if let Some(Composer { purpose, .. }) = &mut self.review.composer {
            *purpose = Purpose::New {
                scope: to,
                line,
                file,
            };
        }
        let Some(new) = self.composer_place() else {
            return;
        };
        if new != old {
            let typed = self
                .review
                .composer
                .as_ref()
                .map(|composer| composer.input.read(cx).value().to_string())
                .unwrap_or_default();
            let waiting = self.review.findings.unsaved(&new).map(str::to_owned);
            self.review.findings.forget_unsaved(&old);
            let words = match waiting {
                Some(waiting) if !typed.trim().is_empty() => format!("{waiting}\n\n{typed}"),
                Some(waiting) => waiting,
                None => typed,
            };
            if let Some(composer) = &self.review.composer {
                put_words(&composer.input, words.clone(), window, cx);
            }
            let _ = self.review.findings.hold_unsaved(new, &words);
            let _ = self.review.findings.flush_unsaved();
        }
        self.push_waiting(cx);
        self.show_composer(window, cx);
    }

    fn problem_in_composer(&mut self, words: &str, cx: &mut Context<Self>) {
        if let Some(composer) = &mut self.review.composer {
            composer.problem = Some(words.to_owned());
        }
        self.push_composer(cx);
    }

    /// Save the words as a finding, close the composer and show the finding where
    /// it is written.
    pub(super) fn save_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(place), Some(composer)) = (self.composer_place(), &self.review.composer) else {
            return;
        };
        let text = composer.input.read(cx).value().to_string();
        let outcome = match &composer.purpose {
            Purpose::Rewrite { id, .. } => {
                let id = id.clone();
                self.review
                    .findings
                    .save_edit(&place, &id, &text)
                    .map_err(Some)
            }
            Purpose::New { scope, line, file } => {
                let (scope, line, file) = (*scope, line.clone(), file.clone());
                match self.new_target(scope, line.as_ref(), file.as_ref(), cx) {
                    Some((against, target)) => self
                        .review
                        .findings
                        .save_new(&place, &text, against, target)
                        .map(|_| ())
                        .map_err(Some),
                    None => Err(None),
                }
            }
        };
        match outcome {
            Ok(()) => {
                self.review.composer = None;
                self.push_composer(cx);
                self.push_findings(cx);
                self.give_keyboard_back(window, cx);
            }
            Err(error) => {
                let words = match error {
                    Some(SaveFindingError::Invalid(DraftError::Empty)) => {
                        "Write something first, or discard it."
                    }
                    Some(SaveFindingError::Invalid(DraftError::TooLong)) => {
                        "This finding is too long to keep."
                    }
                    Some(SaveFindingError::Invalid(DraftError::Full)) => {
                        "This draft holds as many findings as it can."
                    }
                    Some(SaveFindingError::Invalid(_)) => "This finding could not be kept.",
                    Some(SaveFindingError::NotSaved) => {
                        "Could not finish saving this finding on this device. Your words are still here. Try saving again."
                    }
                    None => "This finding has nowhere to go in the review on screen.",
                };
                self.problem_in_composer(words, cx);
                window.refresh();
            }
        }
    }

    /// What a new finding of this scope is written on, and against.
    fn new_target(
        &self,
        scope: Scope,
        line: Option<&LinePick>,
        file: Option<&(FileId, String)>,
        cx: &App,
    ) -> Option<(ComparisonContext, FindingTarget)> {
        let against = self.current_context(cx)?;
        let target = match scope {
            Scope::Change => FindingTarget::Comparison,
            Scope::File => {
                let (file, _) = file?;
                FindingTarget::file(self.detail.read(cx).comparison()?, file)?
            }
            Scope::Line => self.line_target(line?, cx)?,
        };
        Some((against, target))
    }

    /// Whether a different draft can safely take this editor's place.
    pub(super) fn composer_words_are_kept(&self, cx: &App) -> bool {
        let Some(composer) = &self.review.composer else {
            return true;
        };
        let words = composer.input.read(cx).value();
        words.trim().is_empty()
            || self
                .composer_place()
                .as_ref()
                .and_then(|place| self.review.findings.unsaved(place))
                == Some(words.as_ref())
    }

    /// Close the composer and keep its words with the draft, on this device.
    ///
    /// Returns whether the composer closed. When the words could not be kept,
    /// the editor stays open with them and says why, and the keyboard stays in
    /// what is not lost: a caller that was about to open another place must not
    /// go on and replace them.
    pub(super) fn close_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        if self.keep_composer_words(cx).is_err() {
            self.focus_composer(window, cx);
            cx.notify();
            return Err(WordsNotKept);
        }
        self.review.composer = None;
        self.push_composer(cx);
        self.push_waiting(cx);
        self.give_keyboard_back(window, cx);
        cx.notify();
        Ok(())
    }

    /// Throw the words away, and close the composer. This is the one way to lose
    /// them.
    pub(super) fn discard_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.composer_place() {
            self.review.findings.discard_unsaved(&place);
        }
        self.review.composer = None;
        self.push_composer(cx);
        self.push_waiting(cx);
        self.give_keyboard_back(window, cx);
        cx.notify();
    }

    /// Hold what the open composer has typed and write it down. The window's
    /// close and a quit do this, so they have nothing to ask.
    ///
    /// This is the pause path, not a navigation: words a finding could not keep
    /// still reach the draft's places, as they did before leaving became a
    /// step that can refuse, so Esc and quit keep their old behaviour.
    ///
    /// Returns whether every word reached the draft. When they did not, the
    /// editor stays open with exactly what was typed and the reason.
    pub(super) fn keep_composer_words(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        if !self.hold_composer_text(cx) {
            return Err(WordsNotKept);
        }
        if self.review.findings.flush_unsaved().is_err() {
            self.problem_in_composer(
                "Could not finish saving this finding on this device. Your words are still here. \
                 Try saving again.",
                cx,
            );
            return Err(WordsNotKept);
        }
        Ok(())
    }

    /// Hold the open composer's words and write them down because the reviewer
    /// is leaving the review. Unlike a pause, words too long to become a finding
    /// refuse the navigation: printing them into the draft and leaving would
    /// lose the exact input the reviewer typed.
    pub(super) fn keep_composer_words_for_navigation(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        if self.composer_words_are_too_long(cx) {
            self.problem_in_composer(
                &format!(
                    "These words are too long for a finding: shorten them to {} characters \
                     before leaving the review, or discard them.",
                    proofread_review::MAX_FINDING_CHARS
                ),
                cx,
            );
            return Err(WordsNotKept);
        }
        self.keep_composer_words(cx)
    }

    /// Whether the open composer holds words a finding could not keep.
    fn composer_words_are_too_long(&self, cx: &App) -> bool {
        self.review.composer.as_ref().is_some_and(|composer| {
            let words = composer.input.read(cx).value();
            !words.trim().is_empty() && words.chars().count() > proofread_review::MAX_FINDING_CHARS
        })
    }

    /// After the composer, the keyboard is in the diff, where the line is.
    fn give_keyboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail
            .update(cx, |detail, cx| detail.focus_diff(window, cx));
    }

    /// Tell the detail region which places hold words that are not a finding.
    pub(super) fn push_waiting(&mut self, cx: &mut Context<Self>) {
        let waiting = self.review.findings.unsaved_places();
        self.detail
            .update(cx, |detail, cx| detail.set_waiting(waiting, cx));
    }
}

fn line_place(pick: &LinePick) -> ComposerPlace {
    ComposerPlace::Line {
        path: pick.path.clone(),
        side: pick.side,
        line: pick.line,
    }
}

/// Put `words` in the composer's text field with the caret after them, where the
/// reviewer carries on writing.
fn put_words(
    input: &Entity<TextareaState>,
    words: String,
    window: &mut Window,
    cx: &mut Context<Proofread>,
) {
    let end = words.len();
    input.update(cx, |state, cx| {
        state.set_value(words, window, cx);
        state.set_selected_range(end..end, cx);
    });
}
