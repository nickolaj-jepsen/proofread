//! Running a trusted analyzer on the review on screen, in the background.
//!
//! The reviewer presses an analyzer's Run in the Plugin runs view of the list
//! column (the palette's Run an analyzer… opens it). The run then proceeds
//! without a dialog: the reviewer keeps reading, writing and navigating, and one
//! line of the view says it is running and then what it did, while the "more"
//! menu shows that a run is going or has a result not yet seen. There is no
//! prompt per item. What an analyzer adds is written to the private draft,
//! attributed to it and selected for nothing, and its coverage marks go through
//! the same rule as every other mark (so Off records none). If the review has
//! moved to another comparison by the time the result arrives, nothing is
//! written and the status says so.
//!
//! Nothing here selects a finding for a destination, chooses a verdict, submits
//! or exports: the analyzer contract has no operation for those, and this module
//! has no code path that does them for the analyzer.

use gpui_kit::component::button::Button;
use gpui_kit::{ClickEvent, ElementId, Role, div};
use proofread_coverage::CoverageSource;
use proofread_extensions::{
    AnalysisEnd, AnalysisOutcome, AnalysisSubject, Analyzer, AnalyzerResult,
};
use proofread_review::{ComparisonContext, RunOutcome, RunRecord};

use super::*;
use crate::analyzers::{self, Applied, Started};
use crate::findings::Contributor;
use crate::scope::ReviewScope;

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
    /// The visit whose news the line is; zero while it says nothing. A result
    /// from an earlier visit is never news of a later one.
    status_visit: u64,
    /// Runs that ended while the Plugin runs view was not open, and whose
    /// result the reviewer has therefore not seen.
    unseen: usize,
    /// The keyboard focus of each analyzer's Run button, so the keyboard lands
    /// on the first and Enter runs the one that has it.
    focus: std::rc::Rc<std::cell::RefCell<Vec<(String, FocusHandle)>>>,
}

impl AnalyzerUi {
    /// Say something in the status line, as the review on screen knows it.
    pub(super) fn set_status(&mut self, text: String, alert: bool, visit: u64) {
        self.status = Some((text, alert));
        self.status_visit = visit;
    }

    /// What the last run said, and whether it is a failure.
    pub(super) fn status(&self) -> Option<&(String, bool)> {
        self.status.as_ref()
    }

    /// Forget what the last run said, because its review is gone.
    pub(super) fn clear_status(&mut self) {
        self.status = None;
        self.status_visit = 0;
        self.unseen = 0;
    }

    /// The reviewer has the Plugin runs view open: its results are seen.
    pub(super) fn mark_seen(&mut self) {
        self.unseen = 0;
    }

    /// How many runs are going, and how many ended unseen.
    pub(super) fn activity(&self) -> (usize, usize) {
        (self.runs.len(), self.unseen)
    }

    pub(super) fn new() -> Self {
        Self {
            runs: Vec::new(),
            status: None,
            status_visit: 0,
            unseen: 0,
            focus: std::rc::Rc::default(),
        }
    }

    /// Keep the runs that are still going when the review they were started
    /// for is left.
    ///
    /// A run belongs to the review it was started for, not to the window: its
    /// result still has to be recorded in that review's history and said where
    /// the reviewer is now, as *discarded* when that review is no longer the one
    /// on screen. What the last run said of the review being left is not kept:
    /// the next visit has its own status.
    pub(super) fn carry_runs_from(&mut self, previous: &mut Self) {
        self.runs = std::mem::take(&mut previous.runs);
    }

    /// The focus handle of `analyzer`'s Run button, made on first use.
    pub(super) fn handle_for(&self, analyzer: &str, cx: &mut App) -> FocusHandle {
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
    pub(super) fn analyzer_blocker(&self, cx: &App) -> Option<String> {
        if self.shown_scope(cx).is_none() || self.detail.read(cx).comparison().is_none() {
            return Some(
                "Analyzers run on a branch review or a pull request. Open one, and wait for its \
                 files to be shown."
                    .to_owned(),
            );
        }
        None
    }

    pub(super) fn analyzer_is_running(&self, id: &str) -> bool {
        self.review
            .analyzers
            .runs
            .iter()
            .any(|run| run.analyzer.id() == id)
    }

    /// Run `id` on the review on screen, in the background.
    pub(super) fn run_analyzer(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(why) = self.start_analyzer(id, cx) {
            let visit = self.visit;
            self.review.analyzers.set_status(why, true, visit);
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
            visit: self.visit,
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
        let visit = self.visit;
        self.review
            .analyzers
            .set_status(analyzers::running(analyzer.title()), false, visit);
        self.review.analyzers.runs.push(ActiveAnalysis {
            generation,
            run,
            started,
            analyzer,
            at: proofread_clock::now(),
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
        let finished = proofread_clock::now();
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
        // Every outcome answers the visit that started it, not whichever review
        // is on screen when it ends: a failure or a drop from an earlier visit
        // is recorded in its own review's history and must not speak for the
        // visit that replaced it.
        self.sync_findings(cx);
        self.sync_coverage(cx);
        let scope = self.shown_scope(cx);
        let comparison = self
            .detail
            .read(cx)
            .comparison()
            .map(|comparison| comparison.id().clone());
        let wanted = analyzers::still_wanted(
            &active.started,
            self.visit,
            scope.as_ref(),
            comparison.as_ref(),
        );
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
                match &wanted {
                    Ok(()) => {
                        let visit = self.visit;
                        self.review.analyzers.set_status(
                            analyzers::failed(&title, &why),
                            true,
                            visit,
                        );
                    }
                    Err(stale) => self.note_stale_run(active.started.visit, &title, stale),
                }
            }
            AnalysisOutcome::Dropped(why) => {
                self.review.findings.record_run_in(
                    &active.started.scope,
                    record(RunOutcome::Discarded(why.clone()), &nothing),
                );
                match &wanted {
                    Ok(()) => {
                        let visit = self.visit;
                        self.review.analyzers.set_status(
                            analyzers::discarded(&title, &why),
                            false,
                            visit,
                        );
                    }
                    Err(stale) => self.note_stale_run(active.started.visit, &title, stale),
                }
            }
            AnalysisOutcome::Answered(result) => match wanted {
                Err(why) => {
                    self.review.findings.record_run_in(
                        &active.started.scope,
                        record(RunOutcome::Discarded(why.to_owned()), &nothing),
                    );
                    self.note_stale_run(active.started.visit, &title, why);
                }
                Ok(()) => {
                    let applied = self.apply_result(&active, &result, finished, cx);
                    self.review.findings.record_run_in(
                        &active.started.scope,
                        record(RunOutcome::Applied, &applied),
                    );
                    let visit = self.visit;
                    self.review.analyzers.set_status(
                        analyzers::applied(&title, &applied),
                        false,
                        visit,
                    );
                }
            },
        }
        if self.review.column.tab != ColumnTab::PluginRuns {
            self.review.analyzers.unseen += 1;
        }
        self.push_findings(cx);
        self.sync_coverage(cx);
    }

    /// Say what became of a run that no longer belongs to the review on
    /// screen.
    ///
    /// Its record is already in the draft of the review it ran for. A visit
    /// that has already said something of its own keeps that line: a late
    /// result of an earlier visit cannot overwrite news of a later one. What
    /// the earlier visit itself last said (its run was still going when the
    /// review moved) is not newer, so it is replaced by why the result was
    /// discarded.
    fn note_stale_run(&mut self, started_in: u64, title: &str, why: &str) {
        if self.review.analyzers.status_visit > started_in {
            return;
        }
        let visit = self.visit;
        self.review
            .analyzers
            .set_status(analyzers::discarded(title, why), false, visit);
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

    /// The analyzers of the Plugin runs view: what an analyzer is, why none can
    /// be run when that is so, and each analyzer the loaded plugins provide with
    /// its provider and its Run button.
    pub(super) fn analyzers_section(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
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
        let (muted, border) = (theme.muted_foreground, theme.border);
        let note = |id: &'static str, text: String| {
            div()
                .id(id)
                .role(Role::Status)
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child(text)
        };
        let mut content = div()
            .id("proofread-analyzers")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .id("proofread-analyzers-heading")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label("Analyzers")
                    .text_base()
                    .font_semibold()
                    .child("Analyzers"),
            )
            .child(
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
                    .text_size(proofread_theme::SMALL)
                    .text_color(muted)
                    .child(
                        "An analyzer is a plugin you trust with this review. It runs in the \
                         background while you keep reading and writing. What it adds is private \
                         to you, attributed to it, and in the selection like any finding of \
                         yours: it never sends anything, chooses a verdict or asks you about \
                         each item. Its coverage marks follow your coverage setting and appear \
                         in the total under its name.",
                    ),
            );
        if analyzers.is_empty() {
            content = content.child(note(
                "proofread-analyzers-none",
                "No analyzer is available. A plugin that provides one appears here once it is \
                 bundled or you have approved it. Plugins are managed in Plugins\u{2026}, from \
                 the command palette (Ctrl+K)."
                    .to_owned(),
            ));
        }
        if let Some(why) = &blocker {
            content = content.child(note("proofread-analyzers-blocked", why.clone()));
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
            let id = analyzer.id().to_owned();
            let label = format!("Run {}", analyzer.title());
            let button = Button::new(ElementId::Name(
                format!("proofread-analyzer-run/{}", analyzer.id()).into(),
            ))
            .small()
            .outline()
            .label(label.clone())
            .disabled(running || blocker.is_some())
            .accessibility_label(if running {
                format!("{label}: already running")
            } else {
                format!(
                    "{label}: start it in the background for this review. It adds private \
                     findings and coverage marks attributed to it"
                )
            })
            .track_focus(&handles[index])
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.run_analyzer(&id, cx);
            }));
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
                    .pb_2()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_base().child(analyzer.title().to_owned()))
                            .child(
                                div()
                                    .text_size(proofread_theme::SMALL)
                                    .text_color(muted)
                                    .child(from),
                            ),
                    )
                    .child(button),
            );
        }
        content.into_any_element()
    }
}
