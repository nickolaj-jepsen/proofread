//! Writing, reading and keeping private findings in the workspace.
//!
//! The workspace owns the open draft; the detail region draws the findings it
//! is given and reports what the reviewer asked for. Every command here is a
//! change to local state and nothing else: no request is made, nothing is sent,
//! and no file is marked read.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::Dialog,
    input::{InputEvent, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, rems,
};
use proofread_review::{
    ComparisonContext, Delivery, DraftError, FindingId, FindingTarget, Inclusion, ReviewKey,
};

use super::*;
use crate::detail::{DetailEvent, LinePick, LineSpan};
use crate::findings::{self, FindingHandler, PRIVATE_NOTE, ReviewScope};

/// What the editor is writing.
pub(super) enum EditorPurpose {
    /// A new finding about `target`, written against `against`.
    Write {
        target: Box<FindingTarget>,
        against: Box<ComparisonContext>,
        place: String,
        quoted: Option<String>,
    },
    /// New words for an existing finding. A suggestion from a plugin's action
    /// says so above the words, so it is never mistaken for the reviewer's own.
    Rewrite {
        id: FindingId,
        place: String,
        suggestion: Option<String>,
    },
}

/// The editor of one finding, while it is open.
pub(super) struct FindingEditor {
    input: Entity<TextareaState>,
    purpose: EditorPurpose,
    problem: Option<String>,
    _subscription: Subscription,
}

impl Proofread {
    /// The review the workspace shows, when it is one a draft can belong to:
    /// a branch comparison of a local repository, or a pull request.
    ///
    /// A single commit, the sample and a list of several reviews have no draft:
    /// a finding needs a review it can be a private part of.
    ///
    /// A review that is being brought back after a restart, and cannot be shown
    /// yet or at all, keeps the draft it had: the draft belongs to the review,
    /// not to a comparison that has been read.
    pub(super) fn review_scope(&self, cx: &App) -> Option<ReviewScope> {
        self.shown_scope(cx).or_else(|| self.resume_scope())
    }

    /// The draft of the review that is on screen, and only that one.
    pub(super) fn shown_scope(&self, cx: &App) -> Option<ReviewScope> {
        if let Some(branch) = &self.review.branch {
            let ready = branch.ready_comparison()?;
            let repository = self.local.read(cx).summary()?.id().as_str().to_owned();
            let key =
                findings::branch_draft_key(&repository, ready.base().name(), ready.head().name());
            return Some(ReviewScope {
                key,
                base_revision: ready.base().id().to_owned(),
                head_revision: ready.head().id().to_owned(),
            });
        }
        if !matches!(self.active, Some(ActiveSource::Forge { .. })) || !self.files_navigator(cx) {
            return None;
        }
        let reviews = self.extensions.read(cx).forge_reviews()?;
        let review = reviews.reviews().first()?;
        let revision = |role: &str| {
            review
                .metadata()
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| revision.revision().id().to_owned())
        };
        Some(ReviewScope {
            key: ReviewKey::new(
                reviews.source().id().clone(),
                review.metadata().id().clone(),
            ),
            base_revision: revision("Base")?,
            head_revision: revision("Head")?,
        })
    }

    /// Open the draft of the review on screen, and hand its findings to the
    /// detail region. Cheap when nothing changed.
    pub(super) fn sync_findings(&mut self, cx: &mut Context<Self>) {
        let scope = self.review_scope(cx);
        if self.review.findings.follow(scope) {
            // What was said about the review that was closed or replaced is not
            // said about this one: the draft's and the coverage's own notices
            // are dropped by their `follow`, and these are the window's.
            self.review.analyzers.clear_status();
            self.review.file_filter.note = None;
        }
        self.push_findings(cx);
    }

    pub(super) fn push_findings(&mut self, cx: &mut Context<Self>) {
        let shown = self
            .review
            .findings
            .draft()
            .map(|draft| draft.findings().to_vec());
        let marks = self.review.findings.marks();
        self.detail.update(cx, |detail, cx| {
            detail.set_findings(shown, cx);
            detail.set_marks(marks, cx);
        });
        self.sync_finding_actions(cx);
        self.keep_review_record(cx);
        cx.notify();
    }

    /// Whether the open draft is not the one of the review on screen.
    pub(super) fn findings_are_stale(&self, cx: &App) -> bool {
        self.review.findings.scope() != self.review_scope(cx).as_ref()
    }

    /// Answer what the detail region asked about findings.
    pub(super) fn on_detail_event(
        &mut self,
        event: &DetailEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DetailEvent::WriteOnLine(pick) => self.write_on_line(pick.clone(), window, cx),
            DetailEvent::WriteOnFile => self.write_on_file(window, cx),
            DetailEvent::WriteOnComparison => self.write_on_comparison(window, cx),
            DetailEvent::Edit(id) => self.edit_finding(id, window, cx),
            DetailEvent::Remove(id) => self.remove_finding(id, cx),
            DetailEvent::RunAction(id, key) => self.run_finding_action(id, key, cx),
            DetailEvent::PlaceUnmatched(id) => self.place_unmatched(id, cx),
            DetailEvent::KeepUnmatched(id) => self.keep_unmatched(id, cx),
            DetailEvent::LinesSelected(span) => self.restate_selection(span.as_ref(), cx),
            DetailEvent::ReplyTo(_)
            | DetailEvent::SelectThread(_)
            | DetailEvent::SettleReply(..) => {
                self.on_thread_event(event, window, cx);
            }
            DetailEvent::ReadingChoicesChanged => self.persist_workspace(cx),
            DetailEvent::ChooseReviewed { path, reviewed } => {
                self.detail
                    .update(cx, |detail, cx| detail.choose_for_command(path, cx));
                if *reviewed {
                    self.mark_reviewed_and_next(cx);
                } else {
                    self.unmark_reviewed(cx);
                }
            }
            DetailEvent::AllowAnalyzers(file) => self.allow_analyzers(file, cx),
            DetailEvent::LeftAfterItsEnd {
                review,
                file,
                change,
            } => self.mark_left_file(review, file, change.clone(), cx),
        }
    }

    /// The comparison on screen as a finding records it, once there is a draft
    /// to write in.
    fn writing_context(&mut self, cx: &mut Context<Self>) -> Option<ComparisonContext> {
        self.sync_findings(cx);
        let Some(scope) = self.review.findings.scope().cloned() else {
            self.review.findings.say(
                "Private findings are written in a branch review or a pull request. \
                 Open one first.",
            );
            cx.notify();
            return None;
        };
        let comparison = self.detail.read(cx).comparison().cloned();
        let Some(comparison) = comparison else {
            if self.is_resuming() {
                self.review.findings.say(
                    "This review is not shown yet, so a new finding cannot be written against \
                     it. Your saved findings are kept.",
                );
                cx.notify();
                return None;
            }
            self.review
                .findings
                .say("The comparison is still being prepared. Write the finding once it is shown.");
            cx.notify();
            return None;
        };
        Some(ComparisonContext::new(
            &comparison,
            scope.base_revision,
            scope.head_revision,
        ))
    }

    /// Write a finding on the whole comparison.
    pub(super) fn write_on_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(against) = self.writing_context(cx) else {
            return;
        };
        self.open_finding_editor(
            EditorPurpose::Write {
                target: Box::new(FindingTarget::Comparison),
                against: Box::new(against),
                place: "the whole comparison".to_owned(),
                quoted: None,
            },
            String::new(),
            window,
            cx,
        );
    }

    /// Write a finding on the file the diff shows, whatever kind of change it is.
    pub(super) fn write_on_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(against) = self.writing_context(cx) else {
            return;
        };
        let target = {
            let detail = self.detail.read(cx);
            let (Some(comparison), Some(file)) = (detail.comparison(), detail.selected_file_id())
            else {
                return;
            };
            FindingTarget::file(comparison, &file)
        };
        let Some(target) = target else {
            self.review.findings.say("Choose a file first.");
            cx.notify();
            return;
        };
        let place = target
            .file_context()
            .map_or_else(String::new, |file| format!("file {}", file.path()));
        self.open_finding_editor(
            EditorPurpose::Write {
                target: Box::new(target),
                against: Box::new(against),
                place,
                quoted: None,
            },
            String::new(),
            window,
            cx,
        );
    }

    /// The selection in the diff changed: if the notice still holds the words
    /// said about the selection, say what is selected now, or drop them when
    /// nothing is.
    fn restate_selection(&mut self, span: Option<&LineSpan>, cx: &mut Context<Self>) {
        let Some(said) = self.review.selection_hint.clone() else {
            return;
        };
        if self.review.findings.notice() != Some(said.as_str()) {
            self.review.selection_hint = None;
            return;
        }
        match span {
            Some(span) => {
                let words = selection_words(&span.path, span.first, span.last, span.target);
                self.review.selection_hint = Some(words.clone());
                self.review.findings.say(words);
            }
            None => {
                self.review.selection_hint = None;
                self.review.findings.clear_notice();
            }
        }
        cx.notify();
    }

    /// Write a finding on a line: the one given, or the one selected in the diff.
    ///
    /// With nothing selected the keyboard goes into the diff, where the line
    /// is chosen, and the same command writes on it.
    pub(super) fn write_on_line(
        &mut self,
        pick: Option<LinePick>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(against) = self.writing_context(cx) else {
            return;
        };
        let pick = pick.or_else(|| self.detail.read(cx).selected_line(cx));
        let Some(pick) = pick else {
            // No line is chosen yet: take the first line of the change the
            // reviewer is on, and leave the choice of another to the diff's
            // own keys. The same command then writes on it.
            let chosen = self
                .detail
                .update(cx, |detail, cx| detail.select_current_line(window, cx));
            let selected = chosen.is_some();
            let words = match chosen {
                Some(pick) => selection_words(&pick.path, pick.line, pick.line, pick.line),
                None => "This file has no changed line to select. Click a line number to \
                         choose one, or write the finding on the file."
                    .to_owned(),
            };
            self.review.selection_hint = selected.then(|| words.clone());
            self.review.findings.say(words);
            cx.notify();
            return;
        };
        let target = {
            let detail = self.detail.read(cx);
            detail
                .file_at_path(&pick.path)
                .zip(detail.comparison())
                .and_then(|(file, comparison)| {
                    FindingTarget::line(comparison, &file, pick.side, pick.line)
                })
        };
        let Some(target) = target else {
            self.review
                .findings
                .say("That line has no text to write a finding on. Write one on the file instead.");
            cx.notify();
            return;
        };
        let (place, quoted) = match &target {
            FindingTarget::Line(file, line) => (
                format!(
                    "line {} of {} ({} side)",
                    line.line(),
                    file.path(),
                    findings::side_word(line.side())
                ),
                Some(line.text().to_owned()),
            ),
            _ => (String::new(), None),
        };
        self.open_finding_editor(
            EditorPurpose::Write {
                target: Box::new(target),
                against: Box::new(against),
                place,
                quoted,
            },
            String::new(),
            window,
            cx,
        );
    }

    fn edit_finding(&mut self, id: &FindingId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(finding) = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.finding(id))
            .cloned()
        else {
            return;
        };
        self.open_finding_editor(
            EditorPurpose::Rewrite {
                id: id.clone(),
                place: findings::place(&finding),
                suggestion: None,
            },
            finding.text().to_owned(),
            window,
            cx,
        );
    }

    /// Place an unmatched finding on the line the reviewer selected in the diff.
    ///
    /// The reviewer chooses; nothing is guessed. The finding keeps what it was
    /// written on as history, and the new place is a new anchor.
    pub(super) fn place_unmatched(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        let Some(against) = self.current_context(cx) else {
            return;
        };
        let pick = self.detail.read(cx).selected_line(cx);
        let Some(pick) = pick else {
            self.review.findings.say(
                "Select the line first: click its line number in the diff, then choose Place on                  selected line again.",
            );
            cx.notify();
            return;
        };
        let target = {
            let detail = self.detail.read(cx);
            detail
                .file_at_path(&pick.path)
                .zip(detail.comparison().cloned())
        };
        let Some((file, comparison)) = target else {
            self.review
                .findings
                .say("That line is not in a file of this review.");
            cx.notify();
            return;
        };
        match self.review.findings.place_on_line(
            id,
            &comparison,
            &against,
            &file,
            pick.side,
            pick.line,
        ) {
            Ok(()) => {
                if self.review.findings.notice().is_none() {
                    self.review.findings.say(format!(
                        "The private finding is now on line {} of {}. What it was written on is \
                         kept with it.",
                        pick.line, pick.path
                    ));
                }
            }
            Err(_) => self.review.findings.say(
                "That line has no text to place a finding on, or the finding is not waiting for \
                 a place. Choose another line.",
            ),
        }
        self.push_findings(cx);
    }

    /// Keep an unmatched finding as it is: still a line finding, labelled, and
    /// not placed anywhere.
    pub(super) fn keep_unmatched(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if self.review.findings.keep_unmatched(id).is_ok()
            && self.review.findings.notice().is_none()
        {
            self.review
                .findings
                .say("The private finding is kept as it is, not placed on any line.");
        }
        self.push_findings(cx);
    }

    /// The comparison on screen as the findings now stand on it.
    fn current_context(&self, cx: &App) -> Option<ComparisonContext> {
        let scope = self.shown_scope(cx)?;
        let comparison = self.detail.read(cx).comparison()?;
        Some(ComparisonContext::new(
            comparison,
            scope.base_revision,
            scope.head_revision,
        ))
    }

    fn remove_finding(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if self.review.findings.remove(id).is_some() {
            // The notice from the save, when it failed, is the one to keep.
            if self.review.findings.notice().is_none() {
                self.review.findings.say("Private finding removed.");
            }
            self.push_findings(cx);
        }
    }

    /// Open the editor over the workspace, with the keyboard in its text.
    pub(super) fn open_finding_editor(
        &mut self,
        purpose: EditorPurpose,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review.findings.clear_notice();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("What did you notice? A question, a note or a defect.")
                .default_value(text)
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            match event {
                // Ctrl+Enter saves; plain Enter is a new line.
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.save_finding(window, cx),
                InputEvent::Change => {
                    if let Some(editor) = &mut this.review.finding_editor
                        && editor.problem.take().is_some()
                    {
                        window.refresh();
                        cx.notify();
                    }
                }
                _ => {}
            }
        });
        self.review.finding_editor = Some(FindingEditor {
            input: input.clone(),
            purpose,
            problem: None,
            _subscription: subscription,
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_finding_editor(view, dialog, cx))
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn render_finding_editor(
        &self,
        this: Entity<Proofread>,
        dialog: Dialog,
        cx: &mut App,
    ) -> Dialog {
        let Some(editor) = &self.review.finding_editor else {
            return dialog;
        };
        let owner = editor.input.entity_id();
        let (title, place, quoted) = match &editor.purpose {
            EditorPurpose::Write { place, quoted, .. } => {
                ("Write a private finding", place.clone(), quoted.clone())
            }
            EditorPurpose::Rewrite { place, .. } => ("Edit a private finding", place.clone(), None),
        };
        let theme = cx.theme();
        let mut content = div()
            .id("proofread-finding-editor")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .id("proofread-finding-editor-note")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(PRIVATE_NOTE)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{PRIVATE_NOTE}. It may be a question, a note or a defect; \
                         writing it does not mark anything reviewed."
                    )),
            )
            .child({
                let about = format!("About {place}");
                div()
                    .id("proofread-finding-editor-place")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(about.clone())
                    .text_sm()
                    .font_medium()
                    .child(about)
            });
        if let EditorPurpose::Rewrite {
            suggestion: Some(banner),
            ..
        } = &editor.purpose
        {
            content = content.child(
                div()
                    .id("proofread-finding-editor-suggestion")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(banner.clone())
                    .text_sm()
                    .font_medium()
                    .text_color(theme.warning)
                    .child(banner.clone()),
            );
        }
        if let Some(quoted) = quoted {
            content = content.child(
                div()
                    .id("proofread-finding-editor-line")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(format!("The line says: {quoted}"))
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .truncate()
                    .child(quoted),
            );
        }
        content = content.child(
            Textarea::new(&editor.input)
                .accessibility_id("proofread-finding-text")
                .aria_label("Finding text")
                .h(rems(9.)),
        );
        if let Some(problem) = &editor.problem {
            content = content.child(
                div()
                    .id("proofread-finding-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(problem.clone())
                    .text_xs()
                    .text_color(theme.danger)
                    .child(problem.clone()),
            );
        }
        content = content.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Ctrl+Enter saves · Esc cancels"),
        );
        let cancel = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                this.update(cx, |view, cx| {
                    view.review.finding_editor = None;
                    view.complete_deferred_close(cx);
                });
            }
        };
        let save = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| view.save_finding(window, cx));
            }
        };
        let footer = gpui_kit::base::h_flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("proofread-finding-cancel")
                    .small()
                    .ghost()
                    .label("Cancel")
                    .on_click(cancel),
            )
            .child(
                Button::new("proofread-finding-save")
                    .small()
                    .outline()
                    .label("Save finding")
                    .on_click(save),
            );
        dialog
            .title(title)
            .child(content)
            .footer(footer)
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    if view
                        .review
                        .finding_editor
                        .as_ref()
                        .is_some_and(|editor| editor.input.entity_id() == owner)
                    {
                        view.review.finding_editor = None;
                    }
                    view.complete_deferred_close(cx);
                });
            })
    }

    /// Whether the words typed in the open editor would be lost by closing.
    ///
    /// A saved finding is already on disk, so the draft never holds a close
    /// back. Words still being typed are not saved yet, and closing the window
    /// would discard them silently: that one case defers the close, and the
    /// editor says why. Saving them, or cancelling them, completes the close
    /// the reviewer asked for.
    pub(super) fn finding_text_blocks_close(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &self.review.finding_editor else {
            return false;
        };
        let typed = editor.input.read(cx).value().to_string();
        let unchanged = match &editor.purpose {
            EditorPurpose::Rewrite { id, .. } => self
                .review
                .findings
                .draft()
                .and_then(|draft| draft.finding(id))
                .is_some_and(|finding| finding.text() == typed),
            EditorPurpose::Write { .. } => false,
        };
        if typed.trim().is_empty() || unchanged {
            return false;
        }
        if let Some(editor) = &mut self.review.finding_editor {
            editor.problem = Some(
                "This finding is not saved yet. Save it with Ctrl+Enter, or cancel to \
                 discard it, then close the window."
                    .to_owned(),
            );
        }
        cx.notify();
        true
    }

    /// Keep what the editor holds, and close it when the draft took it.
    fn save_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.review.finding_editor else {
            return;
        };
        let text = editor.input.read(cx).value().to_string();
        let outcome = match &editor.purpose {
            EditorPurpose::Write {
                target, against, ..
            } => self
                .review
                .findings
                .add(&text, (**against).clone(), (**target).clone())
                .map(|_| ()),
            EditorPurpose::Rewrite { id, .. } => self.review.findings.edit(id, &text),
        };
        match outcome {
            Ok(()) => {
                self.review.finding_editor = None;
                window.close_dialog(cx);
                self.push_findings(cx);
                self.detail_focus.focus(window, cx);
                // The words are on disk now: a close they were holding back
                // goes ahead.
                self.complete_deferred_close(cx);
            }
            Err(error) => {
                if let Some(editor) = &mut self.review.finding_editor {
                    editor.problem = Some(
                        match error {
                            DraftError::Empty => "Write something first, or cancel.",
                            DraftError::TooLong => "This finding is too long to keep.",
                            DraftError::Full => "This draft holds as many findings as it can.",
                            _ => "This finding could not be kept.",
                        }
                        .to_owned(),
                    );
                }
                window.refresh();
                cx.notify();
            }
        }
    }

    /// Show or hide the draft panel.
    pub(super) fn toggle_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        if self.review.findings.draft().is_none() {
            self.review.findings.say(
                "Private findings are written in a branch review or a pull request. \
                 Open one first.",
            );
            cx.notify();
            return;
        }
        self.review.findings.toggle_panel();
        if self.review.findings.panel_open() {
            self.review.draft_focus.focus(window, cx);
        } else {
            self.detail_focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Hide the draft panel and return the keyboard to the diff.
    pub(super) fn close_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.findings.panel_open() {
            self.review.findings.toggle_panel();
            self.detail_focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Go to where a finding is written: its file, and its line.
    fn show_finding(&mut self, id: &FindingId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(finding) = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.finding(id))
            .cloned()
        else {
            return;
        };
        let shown = self
            .detail
            .update(cx, |detail, cx| detail.reveal_finding(&finding, cx));
        if shown {
            self.review.findings.clear_notice();
            self.detail_focus.focus(window, cx);
        } else {
            self.review
                .findings
                .say("That file is not part of the comparison on screen.");
        }
        cx.notify();
    }

    /// The draft-panel button of the detail pane's heading, with its count.
    pub(super) fn draft_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.review.findings.draft()?.findings().len();
        let open = self.review.findings.panel_open();
        Some(
            Button::new("proofread-draft-toggle")
                .xsmall()
                .ghost()
                .flex_shrink_0()
                .label(format!("Draft · {count}"))
                .selected(open)
                .accessibility_label(format!("Private draft, {}", findings::count_phrase(count)))
                .tooltip("Your private findings for this review. Ctrl+Alt+D")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_draft(window, cx);
                }))
                .into_any_element(),
        )
    }

    /// What the findings commands last said, where the reviewer is looking.
    pub(super) fn render_finding_notice(&self, cx: &App) -> Option<AnyElement> {
        let notice = self.review.findings.notice()?.to_owned();
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-finding-notice")
                .role(Role::Status)
                .test_support()
                .aria_label(notice.clone())
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(notice)
                .into_any_element(),
        )
    }

    /// The private draft's findings, one row each, with the way to each. The
    /// draft panel above the diff and the Findings tab of the list column show
    /// this same list.
    pub(super) fn draft_rows(&self, bounded: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.review.findings.draft()?;
        let offers = self.finding_action_offers(cx);
        let mut action_rows: Vec<Option<AnyElement>> = draft
            .findings()
            .iter()
            .map(|finding| self.draft_action_buttons(finding.id(), &offers, cx))
            .collect();
        let provider = self.opened_provider_title(cx);
        let theme = cx.theme();
        let count = draft.findings().len();
        let forge = self.is_forge_review();
        let on_edit: FindingHandler = {
            let view = cx.entity();
            std::rc::Rc::new(move |id, window, cx| {
                let id = id.clone();
                view.update(cx, |this, cx| this.edit_finding(&id, window, cx));
            })
        };
        let mut rows = div()
            .flex()
            .flex_col()
            .when(bounded, |this| this.max_h(rems(14.)))
            .overflow_y_scrollbar();
        if count == 0 {
            rows = rows.child(
                div()
                    .id("proofread-draft-empty")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("No private findings yet.")
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No private findings yet."),
            );
        }
        for (at, finding) in draft.findings().iter().enumerate() {
            let id = finding.id().clone();
            let go = {
                let id = id.clone();
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.show_finding(&id, window, cx)
                })
            };
            let edit = {
                let id = id.clone();
                let on_edit = on_edit.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| on_edit(&id, window, cx)
            };
            let remove = {
                let id = id.clone();
                cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_finding(&id, cx))
            };
            let label = match findings::attribution(finding) {
                Some(from) => format!("{from}: {}: {}", findings::place(finding), finding.text()),
                None => format!("{}: {}", findings::place(finding), finding.text()),
            };
            let mut provenance = findings::written_against(finding);
            for note in [
                findings::edited_note(finding),
                findings::update_note(finding),
                findings::written_on_note(finding),
            ]
            .into_iter()
            .flatten()
            {
                provenance.push_str(&format!(" · {note}"));
            }
            // Whether it goes to the forge, in words: selection is never colour alone.
            let selected_words = format!("Selected for {provider}");
            let forge_state = forge
                .then(|| {
                    self.review
                        .findings
                        .inclusion(proofread_review::Destination::Forge, finding.id())
                })
                .flatten();
            let selection = forge_state.map(|state| match state {
                Inclusion::In => selected_words.clone(),
                Inclusion::Unplaced => {
                    "Not selected: it cannot be sent, because its line was not found in the \
                     updated review. Place it on a line, keep it as it is, or remove it."
                        .to_owned()
                }
                Inclusion::Delivered(Delivery::Sent) => {
                    format!("Not selected: already sent to {provider}")
                }
                Inclusion::Delivered(Delivery::NotConfirmed) => format!(
                    "Not selected: an earlier attempt may have reached {provider}, so check the \
                     pull request first"
                ),
                Inclusion::LeftOut => format!("Left out of the {provider} review"),
            });
            // What became of it on GitHub, in words, ahead of the rest: where
            // it was sent, or that it never was.
            let standing = self.review.findings.standing(finding.id());
            let chosen_now = forge_state == Some(Inclusion::In);
            let mut became = standing.summary(finding.text());
            if forge
                && chosen_now
                && let Some(warning) = standing.resend_warning()
            {
                became = format!("{became} · Selected again on purpose. {warning}");
            }
            provenance = format!("{became} · {provenance}");
            // The handoff has its own selection, said beside the GitHub one and
            // never merged with it: neither changes the other.
            let handoff_state = self
                .review
                .findings
                .inclusion(proofread_review::Destination::Handoff, finding.id());
            let for_handoff = handoff_state == Some(Inclusion::In);
            let handoff_words = if for_handoff {
                "Selected for the handoff"
            } else {
                "Left out of the handoff"
            };
            let both_selections = match &selection {
                Some(github) => format!("{github} · {handoff_words}"),
                None => handoff_words.to_owned(),
            };
            provenance = format!("{both_selections} · {provenance}");
            let described = format!("{label}. {provenance}");
            let chosen = chosen_now;
            let selectable = forge_state != Some(Inclusion::Unplaced);
            let held_out = matches!(forge_state, Some(Inclusion::Delivered(_)));
            let toggle = {
                let id = id.clone();
                cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_selection(&id, cx))
            };
            let toggle_handoff = {
                let id = id.clone();
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_handoff_selection(&id, cx)
                })
            };
            let has_place = finding.shown_file().is_some();
            let unmatched = finding.is_unmatched() && !finding.is_kept_unmatched();
            let can_place = unmatched && matches!(finding.target(), FindingTarget::Line(..));
            let keep = {
                let id = id.clone();
                cx.listener(move |this, _: &ClickEvent, _, cx| this.keep_unmatched(&id, cx))
            };
            let place_selected = {
                let id = id.clone();
                cx.listener(move |this, _: &ClickEvent, _, cx| this.place_unmatched(&id, cx))
            };
            // The row clips a long finding to one line; the whole of it, and
            // what is said beside it, is one hover away and is the row's name.
            let full = described.clone();
            rows = rows.child(
                div()
                    .id(ElementId::Name(
                        format!("proofread-draft-row/{}", id.as_str()).into(),
                    ))
                    .role(Role::ListItem)
                    .test_support()
                    .aria_label(described)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().min_w_0().truncate().child(label))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.muted_foreground)
                                    .child(provenance),
                            )
                            .children(action_rows[at].take()),
                    )
                    .when(forge, |this| {
                        this.child(
                            Button::new(ElementId::Name(
                                format!("proofread-draft-select/{}", id.as_str()).into(),
                            ))
                            .xsmall()
                            .ghost()
                            .selected(chosen)
                            .disabled(!selectable)
                            .label(if chosen {
                                "Leave out"
                            } else if held_out {
                                "Send again…"
                            } else if selectable {
                                "Put back"
                            } else {
                                "Cannot be sent"
                            })
                            .accessibility_label(if chosen {
                                format!(
                                    "This private finding is in the {provider} review. Leave it \
                                     out"
                                )
                            } else if held_out {
                                format!(
                                    "This private finding is already on {provider}, or may be. \
                                     Put it in the {provider} review again on purpose"
                                )
                            } else if selectable {
                                format!("Put this private finding back in the {provider} review")
                            } else {
                                "This private finding cannot be sent to the forge: its line was \
                                 not found in the updated review"
                                    .to_owned()
                            })
                            .on_click(toggle),
                        )
                    })
                    .child(
                        Button::new(ElementId::Name(
                            format!("proofread-draft-handoff/{}", id.as_str()).into(),
                        ))
                        .xsmall()
                        .ghost()
                        .selected(for_handoff)
                        .label(if for_handoff {
                            "Leave out of handoff"
                        } else {
                            "Put back in handoff"
                        })
                        .accessibility_label(if for_handoff {
                            "This private finding is in the agent handoff. Leave it out"
                        } else {
                            "Put this private finding back in the agent handoff"
                        })
                        .on_click(toggle_handoff),
                    )
                    .when(has_place, |this| {
                        this.child(
                            Button::new(ElementId::Name(
                                format!("proofread-draft-go/{}", id.as_str()).into(),
                            ))
                            .xsmall()
                            .ghost()
                            .label("Show")
                            .accessibility_label("Show where this private finding is")
                            .on_click(go),
                        )
                    })
                    .when(can_place, |this| {
                        this.child(
                            Button::new(ElementId::Name(
                                format!("proofread-draft-place/{}", id.as_str()).into(),
                            ))
                            .xsmall()
                            .ghost()
                            .label("Place on selected line")
                            .accessibility_label(
                                "Place this private finding on the line selected in the diff",
                            )
                            .on_click(place_selected),
                        )
                    })
                    .when(unmatched, |this| {
                        this.child(
                            Button::new(ElementId::Name(
                                format!("proofread-draft-keep/{}", id.as_str()).into(),
                            ))
                            .xsmall()
                            .ghost()
                            .label("Keep as it is")
                            .accessibility_label(
                                "Keep this private finding as it is, not placed on any line",
                            )
                            .on_click(keep),
                        )
                    })
                    .child(
                        Button::new(ElementId::Name(
                            format!("proofread-draft-edit/{}", id.as_str()).into(),
                        ))
                        .xsmall()
                        .ghost()
                        .label("Edit")
                        .accessibility_label("Edit this private finding")
                        .on_click(edit),
                    )
                    .child(
                        Button::new(ElementId::Name(
                            format!("proofread-draft-remove/{}", id.as_str()).into(),
                        ))
                        .xsmall()
                        .ghost()
                        .label("Remove")
                        .accessibility_label("Remove this private finding")
                        .on_click(remove),
                    ),
            );
        }
        Some(rows.into_any_element())
    }

    /// The private draft: every finding of this review, with a way to each.
    pub(super) fn render_draft_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.review.findings.panel_open() {
            return None;
        }
        let draft = self.review.findings.draft()?;
        let rows = self.draft_rows(true, cx);
        let provider = self.opened_provider_title(cx);
        let theme = cx.theme();
        let count = draft.findings().len();
        let forge = self.is_forge_review();
        let chosen_count = self.selected_for_github();
        let sent_count = draft
            .findings()
            .iter()
            .filter(|finding| self.review.findings.standing(finding.id()).was_sent())
            .count();
        let handoff_count = self.selected_for_handoff();
        // A provider that does not take reviews says so where the reviewer
        // would look for the command, not only after pressing it.
        let muted = cx.theme().muted_foreground;
        let submit_unavailable = if forge && self.opened_provider(cx).is_some() {
            self.extensions.read(cx).forge_submit_support().err()
        } else {
            None
        };
        let heading = if forge {
            format!(
                "Private draft · {} · {sent_count} sent to {provider} · {chosen_count} selected \
                 for {provider} · {handoff_count} selected for the handoff · the originals stay \
                 on this device only · Esc closes",
                findings::count_phrase(count)
            )
        } else {
            format!(
                "Private draft · {} · on this device only, never sent · {handoff_count} selected \
                 for the handoff · Esc closes",
                findings::count_phrase(count)
            )
        };
        Some(
            div()
                .id("proofread-draft-panel")
                .role(Role::Group)
                .test_support()
                .aria_label("Private draft")
                .track_focus(&self.review.draft_focus)
                .tab_stop(true)
                .key_context(crate::DRAFT_KEY_CONTEXT)
                // The outline is inset and always reserved, so the panel does
                // not move when it takes or loses the keyboard.
                .border_2()
                .border_color(if self.review.draft_focus.contains_focused(window, cx) {
                    theme.ring
                } else {
                    gpui_kit::transparent_black()
                })
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("proofread-draft-heading")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(heading.clone())
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().min_w_0().flex_1().truncate().child(heading))
                        .child(
                            Button::new("proofread-draft-write-comparison")
                                .xsmall()
                                .ghost()
                                .label("Write on the comparison")
                                .accessibility_label(
                                    "Write a private finding on the whole comparison",
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.write_on_comparison(window, cx)
                                })),
                        )
                        .child(self.analyzers_button(cx))
                        .child(self.runs_button(cx))
                        .child(
                            Button::new("proofread-draft-handoff-open")
                                .xsmall()
                                .ghost()
                                .label("Handoff…")
                                .accessibility_label(
                                    "Prepare the findings selected for the handoff to copy or \
                                     save as Markdown",
                                )
                                .tooltip(
                                    "Preview, copy or save the selected findings as a Markdown \
                                     task for an agent. Nothing is launched. Ctrl+Alt+E",
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.open_handoff(window, cx)
                                })),
                        )
                        .when(forge, |this| {
                            this.child(
                                Button::new("proofread-draft-history")
                                    .xsmall()
                                    .ghost()
                                    .label("History")
                                    .accessibility_label(format!(
                                        "Publication history: what was sent to {provider}, and \
                                         where"
                                    ))
                                    .tooltip(format!(
                                        "What was sent to {provider}, and where. Ctrl+Alt+H"
                                    ))
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.open_publications(window, cx)
                                    })),
                            )
                        })
                        .when(forge, |this| {
                            this.child(
                                Button::new("proofread-draft-submit")
                                    .xsmall()
                                    .ghost()
                                    .label("Submit review…")
                                    .accessibility_label(match &submit_unavailable {
                                        Some(why) => format!(
                                            "Submit the selected findings and a verdict, not \
                                             available: {why}"
                                        ),
                                        None => format!(
                                            "Submit the selected findings and a verdict to \
                                             {provider}"
                                        ),
                                    })
                                    .tooltip(match &submit_unavailable {
                                        Some(why) => why.clone(),
                                        None => format!(
                                            "Submit the selected findings and a verdict as a \
                                             {provider} review. Ctrl+Alt+S"
                                        ),
                                    })
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.open_submission(window, cx)
                                    })),
                            )
                        }),
                )
                .children(submit_unavailable.map(|why| {
                    div()
                        .id("proofread-draft-submit-unavailable")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(why.clone())
                        .px_3()
                        .pb_1()
                        .text_xs()
                        .text_color(muted)
                        .child(why)
                }))
                .children(rows)
                .on_action(cx.listener(|this, _: &crate::CloseDraft, window, cx| {
                    this.close_draft(window, cx);
                }))
                .into_any_element(),
        )
    }
}

/// What the reviewer is told about the lines selected for a finding.
fn selection_words(path: &str, first: usize, last: usize, target: usize) -> String {
    if first == last {
        format!(
            "Selected line {first} of {path}. Shift+Up and Shift+Down move the selection; \
             press Ctrl+Alt+L again to write the finding on it."
        )
    } else {
        format!(
            "Selected lines {first} to {last} of {path}. Shift+Up and Shift+Down move the \
             selection; press Ctrl+Alt+L again to write the finding on line {target}."
        )
    }
}
