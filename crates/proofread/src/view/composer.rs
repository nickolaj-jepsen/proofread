use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::{Focusable as _, Subscription};
use proofread_review::{
    ComparisonContext, ComposerPlace, DraftError, FileId, FindingId, FindingTarget, Shown,
};
use proofread_ui_findings::words as finding_words;

use super::*;
use crate::findings::SaveFindingError;
use proofread_comparison::Side;
use proofread_ui_reader::composer::{ComposerView, Scope, Site, Switch};
use proofread_ui_reader::pick::LinePick;
use proofread_ui_text::MarkdownField;

pub(super) enum Purpose {
    New {
        scope: Scope,
        line: Option<LinePick>,
        file: Option<(FileId, String)>,
    },
    Rewrite {
        id: FindingId,
        suggestion: Option<String>,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WordsNotKept;

pub(super) struct Composer {
    input: Entity<TextareaState>,
    purpose: Purpose,
    problem: Option<String>,
    _subscription: Subscription,
}

impl Proofread {
    pub(crate) fn composer_open(&self) -> bool {
        self.review.composer.is_some()
    }

    pub(super) fn composer_place(&self) -> Option<ComposerPlace> {
        match &self.review.composer.as_ref()?.purpose {
            Purpose::Rewrite { id, .. } => Some(ComposerPlace::Finding(id.clone())),
            Purpose::New { scope, line, file } => match scope {
                Scope::Line => line.as_ref().map(LinePick::place),
                Scope::File => file
                    .as_ref()
                    .map(|(_, path)| ComposerPlace::File { path: path.clone() }),
                Scope::Change => Some(ComposerPlace::Change),
            },
        }
    }

    pub(super) fn compose(
        &mut self,
        mut scope: Scope,
        pick: Option<LinePick>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_page(window, cx);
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
                        let first = self
                            .detail
                            .update(cx, |detail, cx| detail.select_current_line(window, cx));
                        if first.is_none() {
                            // A file with no line to write on, such as a binary one.
                            scope = Scope::File;
                        }
                        first
                    }
                    None => None,
                };
                let chosen = match chosen {
                    Some(pick) if scope == Scope::Line => {
                        Some(self.detail.read(cx).waiting_at(&pick).unwrap_or(pick))
                    }
                    chosen => chosen,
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
            let words = line.as_ref().and_then(too_many_lines).unwrap_or_else(|| {
                "That line has no text to write a finding on. Write one on the file instead."
                    .to_owned()
            });
            self.review.findings.say(words);
            cx.notify();
            return;
        }
        if scope == Scope::Line
            && let Some(pick) = &line
        {
            self.detail
                .update(cx, |detail, cx| detail.show_run(pick, cx));
        }
        let purpose = Purpose::New { scope, line, file };
        self.open_composer(purpose, None, window, cx);
    }

    fn file_of(&self, scope: Scope, pick: Option<&LinePick>, cx: &App) -> Option<(FileId, String)> {
        let detail = self.detail.read(cx);
        let (id, path) = match (scope, pick) {
            (_, Some(pick)) => (detail.file_at_path(&pick.path)?, pick.path.clone()),
            _ => (detail.selected_file_id()?, detail.selected_file_path()?),
        };
        Some((id, path))
    }

    fn line_target(&self, pick: &LinePick, cx: &App) -> Option<FindingTarget> {
        let detail = self.detail.read(cx);
        let file = detail.file_at_path(&pick.path)?;
        FindingTarget::lines(
            detail.comparison()?,
            &file,
            pick.side,
            pick.first..=pick.line,
        )
    }

    pub(super) fn edit_finding(
        &mut self,
        id: &FindingId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rewrite_finding(id, None, None, window, cx);
    }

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

    pub(super) fn rewrite_finding(
        &mut self,
        id: &FindingId,
        text: Option<String>,
        suggestion: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_page(window, cx);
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

    /// The code a suggestion replaces: every line the finding is on, as its
    /// comment is posted on. Empty when the composer is not on a line of this
    /// review, or is on a removed one.
    pub(super) fn suggestion_lines(&self, cx: &App) -> Vec<String> {
        let Some(Site::Line(pick)) = self.composer_site(cx) else {
            return Vec::new();
        };
        if pick.side != Side::Modified {
            return Vec::new();
        }
        match self.line_target(&pick, cx) {
            Some(FindingTarget::Line(_, context)) => context.run().map(str::to_owned).collect(),
            _ => Vec::new(),
        }
    }

    /// Put a `suggestion` block holding the code of the lines into the finding,
    /// with the cursor at the end of it so the reviewer edits the code in place.
    pub(super) fn suggest_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines = self.suggestion_lines(cx);
        let Some(composer) = &self.review.composer else {
            return;
        };
        if lines.is_empty() {
            return;
        }
        let input = composer.input.clone();
        let code = lines.join("\n");
        input.update(cx, |state, cx| {
            let range = state.selected_range();
            let value = state.value();
            let before = &value[..range.start];
            let lead = if before.is_empty() || before.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let after = &value[range.end..];
            let tail = if after.is_empty() || after.starts_with('\n') {
                ""
            } else {
                "\n"
            };
            let fence = fence_for(&code);
            let head = format!("{lead}{fence}suggestion\n");
            let cursor = range.start + head.len() + code.len();
            state.replace(format!("{head}{code}\n{fence}{tail}"), window, cx);
            state.set_selected_range(cursor..cursor, cx);
        });
        self.focus_composer(window, cx);
    }

    pub(super) fn has_waiting_words(&self, id: &FindingId) -> bool {
        self.review
            .findings
            .unsaved(&ComposerPlace::Finding(id.clone()))
            .is_some()
    }

    fn open_composer(
        &mut self,
        purpose: Purpose,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = "What did you notice? A question, a note or a defect.";
        let input = MarkdownField::state(placeholder, "", window, cx);
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.save_composer(window, cx),
                InputEvent::Change => {
                    this.hold_composer_text(cx);
                }
                _ => {}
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

    fn composer_site(&self, cx: &App) -> Option<Site> {
        let in_review = |path: &str| self.detail.read(cx).file_at_path(path).is_some();
        match &self.review.composer.as_ref()?.purpose {
            Purpose::New { scope, line, file } => match scope {
                Scope::Line => line.clone().map(Site::Line),
                Scope::File => file.as_ref().map(|(_, path)| Site::File(path.clone())),
                Scope::Change => Some(Site::Change),
            },
            Purpose::Rewrite { id, .. } => {
                let finding = self.on_screen(self.review.findings.draft()?.finding(id)?);
                let Some(finding) = finding else {
                    return Some(Site::Change);
                };
                Some(match finding.shown() {
                    Shown::Line(file, line) if in_review(file.path()) => Site::Line(LinePick {
                        path: file.path().to_owned(),
                        side: line.side(),
                        first: line.first(),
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
        let (heading, switch, place, suggestion) = match &composer.purpose {
            Purpose::New { scope, line, file } => {
                let mut waiting = Vec::new();
                if let Some(pick) = line
                    && waiting_at(pick.place())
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
                    .map(|pick| pick.words().replacen('l', "L", 1));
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
                    None,
                )
            }
            Purpose::Rewrite { id, suggestion } => {
                let finding = self.review.findings.draft()?.finding(id)?;
                (
                    "Edit finding".to_owned(),
                    None,
                    Some(finding_words::place(finding)),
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
            suggestion,
            suggestable: self.suggestion_lines(cx).len(),
            problem: composer.problem.clone(),
            waiting,
        })
    }

    fn line_choice(&self, line: Option<&LinePick>, cx: &App) -> Option<LinePick> {
        line.cloned()
            .or_else(|| self.detail.read(cx).selected_line(cx))
    }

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
                let too_many = chosen.as_ref().and_then(too_many_lines);
                let Some(pick) = chosen.filter(|pick| self.line_target(pick, cx).is_some()) else {
                    self.problem_in_composer(
                        too_many.as_deref().unwrap_or(
                            "There is no line to write on: select one in the diff first.",
                        ),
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

    fn composer_words_are_too_long(&self, cx: &App) -> bool {
        self.review.composer.as_ref().is_some_and(|composer| {
            let words = composer.input.read(cx).value();
            !words.trim().is_empty() && words.chars().count() > proofread_review::MAX_FINDING_CHARS
        })
    }

    fn give_keyboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail
            .update(cx, |detail, cx| detail.focus_diff(window, cx));
    }

    pub(super) fn push_waiting(&mut self, cx: &mut Context<Self>) {
        let waiting = self.review.findings.unsaved_places();
        self.detail
            .update(cx, |detail, cx| detail.set_waiting(waiting, cx));
    }
}

/// Said of a run that is longer than a finding can be on.
pub(super) fn too_many_lines(pick: &LinePick) -> Option<String> {
    let most = proofread_review::MAX_RUN_LINES;
    (pick.line - pick.first >= most)
        .then(|| format!("A finding is on at most {most} lines. Select fewer."))
}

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

/// The fence of a code block holding `code`: three backticks, or one more than
/// the longest run of them in the code so it never closes early.
fn fence_for(code: &str) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

#[cfg(test)]
mod fence_tests {
    use super::fence_for;

    #[test]
    fn the_fence_is_longer_than_any_backtick_run_in_the_code() {
        assert_eq!(fence_for("let a = 1;"), "```");
        assert_eq!(fence_for("`x` and ``y``"), "```");
        assert_eq!(fence_for("```"), "````");
        assert_eq!(fence_for("a\n`````\nb"), "``````");
    }
}
