//! Running a trusted analyzer on the review on screen, in the background.
//!
//! The reviewer chooses an analyzer (Ctrl+Alt+A, or Analyzers… in the private
//! draft) and presses Run. The run then proceeds without a dialog: the reviewer
//! keeps reading, writing and navigating, and a quiet status line says it is
//! running and then what it did. There is no prompt per item. What an analyzer
//! adds is written to the private draft, attributed to it and selected for
//! nothing, and its coverage marks go through the same rule as every other mark
//! (so Off records none). If the review has moved to another comparison by the
//! time the result arrives, nothing is written and the status says so.
//!
//! Nothing here selects a finding for a destination, chooses a verdict, submits
//! or exports: the analyzer contract has no operation for those, and this module
//! has no code path that does them for the analyzer.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dialog::Dialog,
};
use gpui_kit::{
    ClickEvent, ElementId, InteractiveElement as _, ParentElement as _, Role, Styled as _,
    TestSupportExt as _, div, prelude::FluentBuilder as _,
};
use proofread_extensions::{
    AnalysisEnd, AnalysisOutcome, AnalysisSubject, Analyzer, AnalyzerResult,
};
use proofread_review::{ComparisonContext, CoverageSource, RunOutcome, RunRecord};

use super::*;
use crate::analyzers::{self, Applied, Started};
use crate::coverage::now;
use crate::findings::{Contributor, ReviewScope};

/// A run that was started and has not ended yet.
struct ActiveAnalysis {
    generation: u64,
    run: u64,
    started: Started,
    analyzer: Analyzer,
    at: u64,
}

/// What the workspace remembers about running analyzers.
pub(super) struct AnalyzerUi {
    runs: Vec<ActiveAnalysis>,
    /// What the last run said, until another run says something else.
    status: Option<(String, bool)>,
    dialog_open: bool,
    /// The keyboard focus of each analyzer's Run button, so the keyboard lands
    /// on the first and Enter runs the one that has it.
    focus: std::rc::Rc<std::cell::RefCell<Vec<(String, FocusHandle)>>>,
}

impl AnalyzerUi {
    /// Say something in the status line.
    pub(super) fn set_status(&mut self, text: String, alert: bool) {
        self.status = Some((text, alert));
    }

    /// Forget what the last run said, because its review is gone.
    pub(super) fn clear_status(&mut self) {
        self.status = None;
    }

    pub(super) fn new() -> Self {
        Self {
            runs: Vec::new(),
            status: None,
            dialog_open: false,
            focus: std::rc::Rc::default(),
        }
    }

    /// The focus handle of `analyzer`'s Run button, made on first use.
    fn handle_for(&self, analyzer: &str, cx: &mut App) -> FocusHandle {
        let mut handles = self.focus.borrow_mut();
        if let Some((_, handle)) = handles.iter().find(|(held, _)| held == analyzer) {
            return handle.clone();
        }
        let handle = cx.focus_handle().tab_stop(true);
        handles.push((analyzer.to_owned(), handle.clone()));
        handle
    }
}

impl Proofread {
    /// The analyzers the reviewer may run: those of the plugins that are loaded.
    pub(super) fn available_analyzers(&self, cx: &App) -> Vec<Analyzer> {
        self.extensions.read(cx).analyzers()
    }

    /// Why no analyzer can be run on what is on screen, when that is so.
    fn analyzer_blocker(&self, cx: &App) -> Option<String> {
        if self.shown_scope(cx).is_none() || self.detail.read(cx).comparison().is_none() {
            return Some(
                "Analyzers run on a branch review or a pull request. Open one, and wait for its \
                 files to be shown."
                    .to_owned(),
            );
        }
        None
    }

    fn analyzer_is_running(&self, id: &str) -> bool {
        self.review
            .analyzers
            .runs
            .iter()
            .any(|run| run.analyzer.id() == id)
    }

    /// Open the chooser: every analyzer the loaded plugins provide, each with
    /// its Run command. Running one closes the chooser and carries on in the
    /// background.
    pub(super) fn open_analyzers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        if self.review.analyzers.dialog_open {
            return;
        }
        if self.review.finding_editor.is_some() || self.discussion_editor_open() {
            self.review.findings.say(
                "A finding or a reply is still open in its editor. Save it (Ctrl+Enter) or \
                 cancel it first; nothing is lost either way.",
            );
            cx.notify();
            return;
        }
        if self.review.submission.dialog.is_some() {
            self.close_submission(window, cx);
        }
        if self.review.handoff.dialog.is_some() {
            self.close_handoff(window, cx);
        }
        self.review.analyzers.dialog_open = true;
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_analyzers(view, dialog, cx))
        });
        // The keyboard starts on the first analyzer's Run.
        if let Some(first) = self.available_analyzers(cx).first() {
            let handle = self.review.analyzers.handle_for(first.id(), cx);
            handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn analyzers_dialog_is_open(&self) -> bool {
        self.review.analyzers.dialog_open
    }

    /// Close the chooser to open the list of runs from it.
    pub(super) fn close_analyzers_for_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_analyzers(window, cx);
    }

    fn close_analyzers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.analyzers.dialog_open {
            self.review.analyzers.dialog_open = false;
            window.close_dialog(cx);
        }
        self.detail_focus.focus(window, cx);
        cx.notify();
    }

    /// Run `id` on the review on screen, in the background.
    pub(super) fn run_analyzer(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_analyzers(window, cx);
        if let Err(why) = self.start_analyzer(id, cx) {
            self.review.analyzers.status = Some((why, true));
        }
        cx.notify();
    }

    fn start_analyzer(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        let Some(analyzer) = self
            .available_analyzers(cx)
            .into_iter()
            .find(|analyzer| analyzer.id() == id)
        else {
            return Err(
                "That analyzer is not available: its plugin is not loaded. Approve or enable \
                 the plugin first."
                    .to_owned(),
            );
        };
        if let Some(why) = self.analyzer_blocker(cx) {
            return Err(why);
        }
        if self.analyzer_is_running(id) {
            return Err(format!("{} is already running.", analyzer.title()));
        }
        let (Some(scope), Some(comparison)) = (
            self.shown_scope(cx),
            self.detail.read(cx).comparison().cloned(),
        ) else {
            return Err("There is no review on screen to analyze.".to_owned());
        };
        let (repository, revisions) = self.handoff_subject(cx)?;
        let Some(run) = self.review.findings.take_run_number() else {
            return Err("There is no draft for this review to keep the run in.".to_owned());
        };
        let started = Started {
            scope: scope.clone(),
            comparison: comparison.id().clone(),
        };
        let subject = AnalysisSubject {
            run,
            source: scope.key.source().as_str().to_owned(),
            review: scope.key.review().as_str().to_owned(),
            repository,
            revisions,
            comparison,
        };
        let generation = self
            .extensions
            .update(cx, |host, cx| host.start_analysis(id, &subject, cx))?;
        self.review.analyzers.status = Some((analyzers::running(analyzer.title()), false));
        self.review.analyzers.runs.push(ActiveAnalysis {
            generation,
            run,
            started,
            analyzer,
            at: now(),
        });
        Ok(())
    }

    /// Take what the host learned about runs that ended, and write or discard
    /// each result.
    pub(super) fn advance_analyses(&mut self, cx: &mut Context<Self>) {
        if !self.extensions.read(cx).has_analysis_ends() {
            return;
        }
        let ends = self
            .extensions
            .update(cx, |host, _| host.take_analysis_ends());
        for end in ends {
            self.finish_analysis(end, cx);
        }
        cx.notify();
    }

    fn finish_analysis(&mut self, end: AnalysisEnd, cx: &mut Context<Self>) {
        let Some(position) = self
            .review
            .analyzers
            .runs
            .iter()
            .position(|run| run.generation == end.generation)
        else {
            return;
        };
        let active = self.review.analyzers.runs.remove(position);
        let title = active.analyzer.title().to_owned();
        let finished = now();
        let record = |outcome: RunOutcome, applied: &Applied| RunRecord {
            number: active.run,
            plugin: active.analyzer.plugin().to_owned(),
            title: title.clone(),
            analyzer: active.analyzer.id().to_owned(),
            started: active.at,
            finished,
            comparison: active.started.comparison.clone(),
            base_revision: active.started.scope.base_revision.clone(),
            head_revision: active.started.scope.head_revision.clone(),
            outcome,
            findings_added: applied.findings.added,
            findings_kept: applied.findings.kept,
            findings_refused: applied.findings.full
                + applied.findings.refused
                + applied.refused_total,
            marks_recorded: applied.marks.recorded,
            marks_present: applied.marks.present,
            marks_refused_off: applied.marks.off,
            notes: applied
                .refused
                .iter()
                .map(|note| note.chars().take(proofread_review::MAX_RUN_TEXT).collect())
                .collect(),
            findings_updated: applied.findings.updated,
            findings_withdrawn: applied.findings.withdrawn,
            findings_left: applied.findings.left,
            marks_held: applied.marks.held,
            effects: Some(applied.findings.effects.clone()),
            effects_omitted: applied.findings.omitted,
            undone: None,
        };
        let nothing = Applied::default();
        match end.outcome {
            AnalysisOutcome::Failed(why) => {
                let why = why
                    .chars()
                    .take(proofread_review::MAX_RUN_TEXT)
                    .collect::<String>();
                self.review.findings.record_run_in(
                    &active.started.scope,
                    record(RunOutcome::Failed(why.clone()), &nothing),
                );
                self.review.analyzers.status = Some((analyzers::failed(&title, &why), true));
            }
            AnalysisOutcome::Dropped(why) => {
                self.review.findings.record_run_in(
                    &active.started.scope,
                    record(RunOutcome::Discarded(why.clone()), &nothing),
                );
                self.review.analyzers.status = Some((analyzers::discarded(&title, &why), false));
            }
            AnalysisOutcome::Answered(result) => {
                self.sync_findings(cx);
                self.sync_coverage(cx);
                let scope = self.shown_scope(cx);
                let comparison = self
                    .detail
                    .read(cx)
                    .comparison()
                    .map(|comparison| comparison.id().clone());
                match analyzers::still_wanted(&active.started, scope.as_ref(), comparison.as_ref())
                {
                    Err(why) => {
                        self.review.findings.record_run_in(
                            &active.started.scope,
                            record(RunOutcome::Discarded(why.to_owned()), &nothing),
                        );
                        self.review.analyzers.status =
                            Some((analyzers::discarded(&title, why), false));
                    }
                    Ok(()) => {
                        let applied = self.apply_result(&active, &result, finished, cx);
                        self.review.findings.record_run_in(
                            &active.started.scope,
                            record(RunOutcome::Applied, &applied),
                        );
                        self.review.analyzers.status =
                            Some((analyzers::applied(&title, &applied), false));
                    }
                }
            }
        }
        self.push_findings(cx);
        self.sync_coverage(cx);
    }

    /// Write what a still-wanted run produced: its findings into the draft and
    /// its marks into coverage, each under its own rules.
    fn apply_result(
        &mut self,
        active: &ActiveAnalysis,
        result: &AnalyzerResult,
        at: u64,
        cx: &mut Context<Self>,
    ) -> Applied {
        let who = Contributor {
            plugin: active.analyzer.plugin().to_owned(),
            title: active.analyzer.title().to_owned(),
            run: active.run,
            at,
        };
        let scope: &ReviewScope = &active.started.scope;
        let against = self.detail.read(cx).comparison().map(|comparison| {
            ComparisonContext::new(comparison, &scope.base_revision, &scope.head_revision)
        });
        let mut findings = match against {
            Some(against) => self.review.findings.contribute(
                &result.findings,
                &result.withdrawals,
                &against,
                &who,
            ),
            None => Default::default(),
        };
        let marks = self.review.coverage.mark_many(
            &result.marks,
            &CoverageSource::plugin(&who.plugin, &who.title, who.run),
        );
        let path_of = |file: &proofread_review::FileId| {
            self.detail
                .read(cx)
                .comparison()
                .and_then(|comparison| comparison.file(file))
                .map(|changed| changed.path().to_owned())
                .unwrap_or_else(|| file.as_str().to_owned())
        };
        for file in &marks.recorded_files {
            findings.note(proofread_review::RunEffect::Marked {
                file: file.clone(),
                path: path_of(file),
            });
        }
        for file in &marks.held_files {
            findings.note(proofread_review::RunEffect::LeftUnreviewed {
                file: file.clone(),
                path: path_of(file),
            });
        }
        let mut refused = result.refused.clone();
        for why in &findings.refused_items {
            if refused.len() < proofread_extensions::MAX_REFUSAL_NOTES {
                refused.push(why.clone());
            }
        }
        Applied {
            refused_total: result.refused_total + findings.refused_items.len(),
            refused,
            findings,
            marks,
        }
    }

    /// The quiet status of the last run, where the reviewer is looking.
    pub(super) fn render_analyzer_status(&self, cx: &App) -> Option<gpui_kit::AnyElement> {
        let (text, alert) = self.review.analyzers.status.clone()?;
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-analyzer-status")
                .role(if alert { Role::Alert } else { Role::Status })
                .test_support()
                .aria_label(text.clone())
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(if alert {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(text)
                .into_any_element(),
        )
    }

    /// The Analyzers… button of the private draft's heading.
    pub(super) fn analyzers_button(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let count = self.available_analyzers(cx).len();
        Button::new("proofread-draft-analyzers")
            .xsmall()
            .ghost()
            .label("Analyzers…")
            .accessibility_label(if count == 0 {
                "Analyzers: none is available".to_owned()
            } else {
                format!("Analyzers: run a trusted analyzer in the background, {count} available")
            })
            .tooltip(
                "Run a trusted analyzer on this review in the background. Its findings are \
                 private to you and in the selection like any finding of yours. Ctrl+Alt+A",
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_analyzers(window, cx);
            }))
            .into_any_element()
    }

    fn render_analyzers(&self, this: Entity<Proofread>, dialog: Dialog, cx: &mut App) -> Dialog {
        let analyzers = self.extensions.read(cx).analyzers();
        let handles: Vec<FocusHandle> = analyzers
            .iter()
            .map(|analyzer| self.review.analyzers.handle_for(analyzer.id(), cx))
            .collect();
        let bundled: Vec<bool> = {
            let host = self.extensions.read(cx);
            analyzers
                .iter()
                .map(|analyzer| host.analyzer_is_bundled(analyzer))
                .collect()
        };
        let blocker = self.analyzer_blocker(cx);
        let theme = cx.theme();
        let mut content = div()
            .id("proofread-analyzers")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0();
        content = content.child(
            div()
                .id("proofread-analyzers-note")
                .role(Role::Label)
                .test_support()
                .aria_label(
                    "An analyzer is a plugin you trust with this review. It runs in the \
                     background; you keep reading and writing.",
                )
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .child(
                    "An analyzer is a plugin you trust with this review. It runs in the \
                     background while you keep reading and writing. What it adds is private to \
                     you, attributed to it, and in the selection like any finding of yours: it \
                     never sends anything, chooses a verdict or asks you about each item. Its coverage marks follow \
                     your coverage setting and appear in the total under its name.",
                ),
        );
        if analyzers.is_empty() {
            content = content.child(
                div()
                    .id("proofread-analyzers-none")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("No analyzer is available.")
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        "No analyzer is available. A plugin that provides one appears here once \
                         it is bundled or you have approved it in Plugins.",
                    ),
            );
        }
        if let Some(why) = &blocker {
            content = content.child(
                div()
                    .id("proofread-analyzers-blocked")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(why.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(why.clone()),
            );
        }
        for (index, analyzer) in analyzers.iter().enumerate() {
            let running = self.analyzer_is_running(analyzer.id());
            let from = if bundled[index] {
                format!("ships with Proofread (plugin {})", analyzer.plugin())
            } else {
                format!(
                    "installed by you and approved (plugin {})",
                    analyzer.plugin()
                )
            };
            let disabled = running || blocker.is_some();
            let id = analyzer.id().to_owned();
            let run = {
                let this = this.clone();
                let id = id.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    this.update(cx, |view, cx| view.run_analyzer(&id, window, cx));
                }
            };
            let label = format!("Run {}", analyzer.title());
            let button = Button::new(ElementId::Name(
                format!("proofread-analyzer-run/{}", analyzer.id()).into(),
            ))
            .small()
            .outline()
            .label(label.clone())
            .disabled(disabled)
            .accessibility_label(if running {
                format!("{label}: already running")
            } else {
                format!(
                    "{label}: start it in the background for this review. It adds private \
                     findings and coverage marks attributed to it"
                )
            })
            .on_click(run);
            let button = button.track_focus(&handles[index]);
            content = content.child(
                div()
                    .id(ElementId::Name(
                        format!("proofread-analyzer/{}", analyzer.id()).into(),
                    ))
                    .role(Role::ListItem)
                    .test_support()
                    .aria_label(format!("{}, {from}", analyzer.title()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().child(analyzer.title().to_owned()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(from),
                            ),
                    )
                    .child(button)
                    .when(running, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("running"),
                        )
                    }),
            );
        }
        let close = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| view.close_analyzers(window, cx));
            }
        };
        dialog
            .title("Analyzers")
            .child(content)
            .on_ok({
                // Enter runs the analyzer whose Run has the keyboard, or the
                // first that can be run.
                let this = this.clone();
                let handles = self.review.analyzers.focus.clone();
                let order: Vec<String> = analyzers
                    .iter()
                    .filter(|analyzer| !self.analyzer_is_running(analyzer.id()))
                    .map(|analyzer| analyzer.id().to_owned())
                    .collect();
                let blocked = blocker.is_some();
                move |_, window, cx| {
                    if blocked {
                        return false;
                    }
                    let focused = handles
                        .borrow()
                        .iter()
                        .find(|(id, handle)| handle.is_focused(window) && order.contains(id))
                        .map(|(id, _)| id.clone());
                    if let Some(id) = focused.or_else(|| order.first().cloned()) {
                        this.update(cx, |view, cx| view.run_analyzer(&id, window, cx));
                    }
                    false
                }
            })
            .footer(
                gpui_kit::base::h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("proofread-analyzers-runs")
                            .small()
                            .outline()
                            .label("Plugin runs\u{2026}")
                            .accessibility_label(
                                "Plugin runs: inspect or undo what an analyzer did. Ctrl+Alt+I",
                            )
                            .on_click({
                                let this = this.clone();
                                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                    this.update(cx, |view, cx| view.open_runs(window, cx));
                                }
                            }),
                    )
                    .child(
                        Button::new("proofread-analyzers-close")
                            .small()
                            .ghost()
                            .label("Close")
                            .on_click(close),
                    ),
            )
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    view.review.analyzers.dialog_open = false;
                    view.complete_deferred_close(cx);
                });
            })
    }
}
