//! Inspecting and undoing a plugin run.
//!
//! **Plugin runs…** (Ctrl+Alt+I, or the button beside Analyzers…) lists every run
//! kept with the draft of the review on screen. **Inspect** shows one run's
//! effects one by one with their state now, and **Undo run…** shows exactly what
//! will be undone and what will be kept, and why, before one explicit
//! confirmation. An undo reverses only what is still attributable to the run
//! and untouched since; it never selects, submits or exports anything, and it
//! never reads or changes a publication record, so it cannot imply that
//! anything was taken back from GitHub.
//!
//! Keys inside the dialog: Tab and Shift+Tab move between the buttons, Space
//! presses the focused one, and Enter does what the dialog's primary action is
//! (inspect the focused run or the newest, open the undo preview, or confirm the
//! undo) unless the focused button is Back or Cancel, which it presses. Esc
//! closes the dialog; nothing is undone by closing it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dialog::Dialog,
};
use gpui_kit::{
    ClickEvent, ElementId, InteractiveElement as _, ParentElement as _, Role, Styled as _,
    TestSupportExt as _, div, rems,
};
use proofread_review::{CoverageMode, FileId, ReviewDraft};

use super::*;
use crate::coverage::now;
use crate::findings::{Finish, past};
use crate::runs::{self, Plan, Step, World};

/// What the dialog shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunsMode {
    List,
    Inspect(u64),
    Undo(u64),
}

/// What the workspace remembers about the runs dialog.
pub(super) struct RunsUi {
    dialog_open: bool,
    mode: RunsMode,
    /// What the last undo could not do, shown in the dialog until it changes.
    problem: Vec<String>,
    focus: Rc<RefCell<Vec<(String, FocusHandle)>>>,
}

impl RunsUi {
    pub(super) fn new() -> Self {
        Self {
            dialog_open: false,
            mode: RunsMode::List,
            problem: Vec::new(),
            focus: Rc::default(),
        }
    }

    fn handle_for(&self, name: &str, cx: &mut App) -> FocusHandle {
        let mut handles = self.focus.borrow_mut();
        if let Some((_, handle)) = handles.iter().find(|(held, _)| held == name) {
            return handle.clone();
        }
        let handle = cx.focus_handle().tab_stop(true);
        handles.push((name.to_owned(), handle.clone()));
        handle
    }

    fn focused(&self, window: &Window) -> Option<String> {
        self.focus
            .borrow()
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(name, _)| name.clone())
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

impl Proofread {
    /// Evaluate `read` against the draft, coverage and publications of the review
    /// on screen. `None` when no review is open.
    fn with_run_world<R>(
        &self,
        cx: &App,
        read: impl FnOnce(&ReviewDraft, &World) -> R,
    ) -> Option<R> {
        let draft = self.review.findings.draft()?;
        let standings = self.review.findings.standings();
        let changes = |file: &FileId| self.review.coverage.change_on_screen(file).cloned();
        let provider_title = self.hint_provider_title(cx);
        let world = World {
            draft,
            standings: &standings,
            coverage: self.review.coverage.record(),
            changes: &changes,
            provider_title: &provider_title,
        };
        Some(read(draft, &world))
    }

    /// Open the list of runs of the review on screen.
    pub(super) fn open_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        if self.analyzers_dialog_is_open() {
            self.close_analyzers_for_runs(window, cx);
        }
        if self.review.runs.dialog_open {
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
        self.review.runs.dialog_open = true;
        self.review.runs.mode = RunsMode::List;
        self.review.runs.problem.clear();
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_runs(view, dialog, cx))
        });
        self.focus_runs(window, cx);
        cx.notify();
    }

    fn close_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.runs.dialog_open {
            self.review.runs.dialog_open = false;
            window.close_dialog(cx);
        }
        self.detail_focus.focus(window, cx);
        cx.notify();
    }

    fn show_runs(&mut self, mode: RunsMode, window: &mut Window, cx: &mut Context<Self>) {
        self.review.runs.mode = mode;
        self.review.runs.problem.clear();
        self.focus_runs(window, cx);
        cx.notify();
    }

    /// Put the keyboard on the primary control of what the dialog shows.
    fn focus_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = match self.review.runs.mode {
            RunsMode::List => self
                .review
                .findings
                .draft()
                .and_then(|draft| draft.runs().last())
                .map(|run| format!("inspect/{}", run.number))
                .unwrap_or_else(|| "close".to_owned()),
            RunsMode::Inspect(number) => {
                let undone = self
                    .review
                    .findings
                    .draft()
                    .and_then(|draft| draft.run(number))
                    .is_none_or(|run| run.undone.is_some());
                if undone { "back" } else { "undo" }.to_owned()
            }
            RunsMode::Undo(_) => "confirm".to_owned(),
        };
        let handle = self.review.runs.handle_for(&name, cx);
        handle.focus(window, cx);
    }

    /// What undoing `number` would do, as it stands now.
    fn undo_plan(&self, number: u64, cx: &App) -> Option<Plan> {
        self.with_run_world(cx, |draft, world| {
            let run = draft.run(number)?;
            Some(runs::plan_undo(run, world))
        })
        .flatten()
    }

    /// Undo run `number` once, as the reviewer confirmed.
    fn undo_run(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        let Some(run) = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.run(number))
            .cloned()
        else {
            return;
        };
        if run.undone.is_some() {
            return;
        }
        let Some(plan) = self.undo_plan(number, cx) else {
            return;
        };
        if plan.is_empty() {
            return;
        }
        let off = self.review.coverage.mode() == CoverageMode::Off;
        let mut done_before = Vec::new();
        let mut not_done = Vec::new();
        let files = plan.mark_files();
        if !files.is_empty() {
            match self
                .review
                .coverage
                .remove_run_marks(&files, &run.plugin, run.number)
            {
                Some(removed) => {
                    let mut lines: Vec<String> = plan
                        .steps
                        .iter()
                        .filter_map(|(step, line)| match step {
                            Step::RemoveMark(file) if removed.contains(file) => Some(past(line)),
                            _ => None,
                        })
                        .collect();
                    if off && !lines.is_empty() {
                        lines.push(
                            "Coverage is off, so you will not see these marks go until you turn \
                             it back on"
                                .to_owned(),
                        );
                    }
                    done_before = lines;
                }
                None => not_done.push(format!(
                    "{} could not be removed: coverage could not be saved on this device, so \
                     they are still marked",
                    plural(files.len(), "coverage mark", "coverage marks")
                )),
            }
        }
        let applied = self.review.findings.undo_steps(
            &plan.steps,
            Some(Finish {
                number,
                at: now(),
                done_before: done_before.clone(),
                kept: plan.kept.clone(),
                not_done: not_done.clone(),
            }),
        );
        let title = run.title.clone();
        let mut problem = not_done;
        problem.extend(applied.failed.iter().cloned());
        if applied.finished {
            let findings = plan
                .steps
                .iter()
                .filter(|(step, _)| matches!(step, Step::RemoveFinding(_)))
                .count();
            let restored = plan
                .steps
                .iter()
                .filter(|(step, _)| matches!(step, Step::RestoreRevised(_) | Step::PutBack(_)))
                .count();
            let mut parts = Vec::new();
            if findings > 0 {
                parts.push(format!(
                    "removed {}",
                    plural(findings, "finding", "findings")
                ));
            }
            if restored > 0 {
                parts.push(format!(
                    "restored {}",
                    plural(restored, "finding", "findings")
                ));
            }
            if !files.is_empty() {
                parts.push(format!(
                    "removed {}",
                    plural(files.len(), "coverage mark", "coverage marks")
                ));
            }
            let mut text = format!("Undid run {number} of {title}: {}", parts.join(", "));
            let kept = plan
                .kept
                .iter()
                .filter(|line| !crate::runs::is_nothing_to_undo(line))
                .count();
            if kept > 0 {
                text.push_str(&format!(
                    " \u{b7} kept {} (Inspect says why)",
                    plural(kept, "effect", "effects")
                ));
            }
            let gone = plan.kept.len() - kept;
            if gone > 0 {
                text.push_str(&format!(
                    " \u{b7} {} already gone (Inspect says which)",
                    plural(gone, "effect was", "effects were")
                ));
            }
            text.push_str(&format!(
                ". Nothing on {} was changed.",
                self.hint_provider_title(cx)
            ));
            self.review.analyzers.set_status(text, false);
            self.show_runs(RunsMode::Inspect(number), window, cx);
        } else {
            let mut done: Vec<String> = done_before;
            done.extend(applied.done.iter().cloned());
            let mut text = format!("Run {number} of {title} was not fully undone.");
            if !done.is_empty() {
                text.push_str(&format!(" Undone: {}.", done.join("; ")));
            }
            text.push_str(&format!(
                " Not undone: {}. The run is still listed and can be undone again.",
                problem.join("; ")
            ));
            self.review.analyzers.set_status(text, true);
            self.review.runs.mode = RunsMode::Undo(number);
            self.review.runs.problem = problem;
        }
        self.push_findings(cx);
        self.sync_coverage(cx);
        cx.notify();
    }

    fn text_line(id: String, text: String, muted: bool, cx: &App) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        div()
            .id(ElementId::Name(id.into()))
            .role(Role::Label)
            .test_support()
            .aria_label(text.clone())
            .min_w_0()
            .whitespace_normal()
            .text_xs()
            .text_color(if muted {
                theme.muted_foreground
            } else {
                theme.foreground
            })
            .child(text)
            .into_any_element()
    }

    fn render_runs(&self, this: Entity<Proofread>, dialog: Dialog, cx: &mut App) -> Dialog {
        let mode = self.review.runs.mode;
        let mut content = div()
            .id("proofread-runs")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0();
        let mut footer = gpui_kit::base::h_flex().justify_end().gap_2();
        let title;
        let button = |name: &str, label: &str, access: String, cx: &mut App| {
            let handle = self.review.runs.handle_for(name, cx);
            Button::new(ElementId::Name(format!("proofread-runs-{name}").into()))
                .small()
                .outline()
                .label(label.to_owned())
                .accessibility_label(access)
                .track_focus(&handle)
        };
        let no_review = self.review.findings.draft().is_none();
        match mode {
            RunsMode::List => {
                title = "Plugin runs".to_owned();
                content = content.child(Self::text_line(
                    "proofread-runs-note".to_owned(),
                    format!(
                        "Every run of a trusted analyzer on this review, newest first. Inspect shows \
                     what a run did and where each effect stands now; Undo run reverses what is \
                     still its own as one action. Nothing here changes anything on {}.",
                        self.hint_provider_title(cx)
                    ),
                    true,
                    cx,
                ));
                let rows: Vec<_> = self
                    .review
                    .findings
                    .draft()
                    .map(|draft| draft.runs().iter().rev().cloned().collect())
                    .unwrap_or_default();
                if no_review || rows.is_empty() {
                    content = content.child(Self::text_line(
                        "proofread-runs-none".to_owned(),
                        if no_review {
                            "Open a review to see its plugin runs.".to_owned()
                        } else {
                            "No plugin has run on this review yet. Ctrl+Alt+A starts an analyzer."
                                .to_owned()
                        },
                        true,
                        cx,
                    ));
                }
                for run in rows {
                    let number = run.number;
                    let row_text = runs::row(&run);
                    let inspect = {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| {
                                view.show_runs(RunsMode::Inspect(number), window, cx)
                            });
                        }
                    };
                    let inspect_button = button(
                        &format!("inspect/{number}"),
                        "Inspect",
                        format!("Inspect run {number} of {}", run.title),
                        cx,
                    )
                    .on_click(inspect);
                    content = content.child(
                        div()
                            .id(ElementId::Name(format!("proofread-run/{number}").into()))
                            .role(Role::ListItem)
                            .test_support()
                            .aria_label(row_text.clone())
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal()
                                    .text_sm()
                                    .child(row_text),
                            )
                            .child(inspect_button),
                    );
                }
            }
            RunsMode::Inspect(number) | RunsMode::Undo(number) => {
                let inspection = self
                    .with_run_world(cx, |draft, world| {
                        draft
                            .run(number)
                            .map(|run| (run.clone(), runs::inspect(run, world)))
                    })
                    .flatten();
                let Some((run, inspection)) = inspection else {
                    title = "Plugin runs".to_owned();
                    content = content.child(Self::text_line(
                        "proofread-runs-missing".to_owned(),
                        "That run is no longer kept.".to_owned(),
                        true,
                        cx,
                    ));
                    return dialog.title(title).child(content).footer(footer).on_close(
                        move |_, _, cx| {
                            this.update(cx, |view, cx| {
                                view.review.runs.dialog_open = false;
                                view.complete_deferred_close(cx);
                            });
                        },
                    );
                };
                if let RunsMode::Undo(_) = mode {
                    title = format!("Undo run {number} of {}?", run.title);
                    let plan = self.undo_plan(number, cx).unwrap_or_default();
                    let off = self.review.coverage.mode() == CoverageMode::Off;
                    content = content.child(Self::text_line(
                        "proofread-undo-intro".to_owned(),
                        "This is one action: it reverses together everything below that is still \
                         attributable to this run and that you have not touched since. It never \
                         selects, submits or exports anything, and it does not change your own \
                         work or any other run."
                            .to_owned(),
                        true,
                        cx,
                    ));
                    for (index, line) in self.review.runs.problem.iter().enumerate() {
                        content = content.child(Self::text_line(
                            format!("proofread-undo-problem/{index}"),
                            format!("\u{2717} Not undone: {line}"),
                            false,
                            cx,
                        ));
                    }
                    content = content.child(Self::text_line(
                        "proofread-undo-will-heading".to_owned(),
                        format!("Will be undone ({})", plan.steps.len()),
                        false,
                        cx,
                    ));
                    if plan.steps.is_empty() {
                        content = content.child(Self::text_line(
                            "proofread-undo-nothing".to_owned(),
                            "Nothing: everything this run did has been changed since, or is \
                             already gone."
                                .to_owned(),
                            true,
                            cx,
                        ));
                    }
                    for (index, (_, line)) in plan.steps.iter().enumerate() {
                        content = content.child(Self::text_line(
                            format!("proofread-undo-step/{index}"),
                            format!("\u{2713} Will {line}"),
                            false,
                            cx,
                        ));
                    }
                    if off && !plan.mark_files().is_empty() {
                        content = content.child(Self::text_line(
                            "proofread-undo-off".to_owned(),
                            format!(
                                "Coverage is off. {} this run made will be removed from the \
                                 review's record anyway, because undoing a run is not collecting \
                                 coverage; you will not see them go until you turn coverage back on.",
                                plural(plan.mark_files().len(), "mark", "marks")
                            ),
                            false,
                            cx,
                        ));
                    }
                    let (gone, kept): (Vec<&String>, Vec<&String>) = plan
                        .kept
                        .iter()
                        .partition(|line| crate::runs::is_nothing_to_undo(line));
                    if !kept.is_empty() || gone.is_empty() {
                        content = content.child(Self::text_line(
                            "proofread-undo-keep-heading".to_owned(),
                            format!("Will be kept ({})", kept.len()),
                            false,
                            cx,
                        ));
                    }
                    if kept.is_empty() && gone.is_empty() {
                        content = content.child(Self::text_line(
                            "proofread-undo-keep-none".to_owned(),
                            "Nothing: everything this run did is still its own.".to_owned(),
                            true,
                            cx,
                        ));
                    }
                    for (index, line) in kept.iter().enumerate() {
                        content = content.child(Self::text_line(
                            format!("proofread-undo-kept/{index}"),
                            format!("\u{2298} Kept: {line}"),
                            false,
                            cx,
                        ));
                    }
                    for (index, line) in gone.iter().enumerate() {
                        content = content.child(Self::text_line(
                            format!("proofread-undo-nothing-to-undo/{index}"),
                            format!("\u{2298} Nothing to undo: {line}"),
                            false,
                            cx,
                        ));
                    }
                    content = content.child(Self::text_line(
                        "proofread-undo-github".to_owned(),
                        format!(
                            "Undoing a run changes nothing on {}: a review or comment already \
                             sent stays there, and the publication history is not touched.",
                            self.hint_provider_title(cx)
                        ),
                        true,
                        cx,
                    ));
                    let confirm = {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| view.undo_run(number, window, cx));
                        }
                    };
                    let cancel = {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| {
                                view.show_runs(RunsMode::Inspect(number), window, cx)
                            });
                        }
                    };
                    footer = footer
                        .child(
                            button(
                                "cancel",
                                "Cancel",
                                "Cancel: go back to the run without undoing anything".to_owned(),
                                cx,
                            )
                            .on_click(cancel),
                        )
                        .child(
                            button(
                                "confirm",
                                "Undo run",
                                format!(
                                    "Undo run {number}: reverse what is listed as undone, in one \
                                     action. Enter also confirms"
                                ),
                                cx,
                            )
                            .disabled(plan.is_empty())
                            .on_click(confirm),
                        );
                } else {
                    title = inspection.heading.clone();
                    for (index, fact) in inspection.facts.iter().enumerate() {
                        content = content.child(Self::text_line(
                            format!("proofread-inspect-fact/{index}"),
                            fact.clone(),
                            index > 0,
                            cx,
                        ));
                    }
                    for (index, line) in inspection.undone.iter().enumerate() {
                        content = content.child(Self::text_line(
                            format!("proofread-inspect-undone/{index}"),
                            format!("\u{21b6} {line}"),
                            false,
                            cx,
                        ));
                    }
                    if let Some(details) = &inspection.details {
                        content = content.child(Self::text_line(
                            "proofread-inspect-details".to_owned(),
                            details.clone(),
                            true,
                            cx,
                        ));
                    }
                    content = content.child(Self::text_line(
                        "proofread-inspect-effects-heading".to_owned(),
                        format!("Effects ({})", inspection.entries.len()),
                        false,
                        cx,
                    ));
                    if inspection.entries.is_empty() {
                        content = content.child(Self::text_line(
                            "proofread-inspect-no-effects".to_owned(),
                            "This run changed nothing.".to_owned(),
                            true,
                            cx,
                        ));
                    }
                    let theme = cx.theme();
                    let (border, muted) = (theme.border, theme.muted_foreground);
                    for (index, entry) in inspection.entries.iter().enumerate() {
                        let mut label = format!("{} {}", entry.symbol, entry.what);
                        if let Some(wrote) = &entry.wrote {
                            label.push_str(&format!(". It wrote: \u{201c}{wrote}\u{201d}"));
                        }
                        let now = format!("Now: {}", entry.states.join("; "));
                        label.push_str(&format!(". {now}"));
                        let mut item = div()
                            .id(ElementId::Name(
                                format!("proofread-inspect-effect/{index}").into(),
                            ))
                            .role(Role::ListItem)
                            .test_support()
                            .aria_label(label)
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .min_w_0()
                            .whitespace_normal()
                            .pl_2()
                            .border_l_2()
                            .border_color(border)
                            .child(
                                div()
                                    .text_sm()
                                    .child(format!("{} {}", entry.symbol, entry.what)),
                            );
                        if let Some(wrote) = &entry.wrote {
                            item = item.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("It wrote: \u{201c}{wrote}\u{201d}")),
                            );
                        }
                        item = item.child(div().text_xs().child(now));
                        content = content.child(item);
                    }
                    if !inspection.refused.is_empty() {
                        content = content.child(Self::text_line(
                            "proofread-inspect-refused-heading".to_owned(),
                            "Refused or not done".to_owned(),
                            false,
                            cx,
                        ));
                        for (index, line) in inspection.refused.iter().enumerate() {
                            content = content.child(Self::text_line(
                                format!("proofread-inspect-refused/{index}"),
                                format!("\u{2717} {line}"),
                                true,
                                cx,
                            ));
                        }
                    }
                    let back = {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| view.show_runs(RunsMode::List, window, cx));
                        }
                    };
                    let undo = {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| {
                                view.show_runs(RunsMode::Undo(number), window, cx)
                            });
                        }
                    };
                    let undone = run.undone.is_some();
                    footer = footer
                        .child(
                            button(
                                "back",
                                "Back to runs",
                                "Back to the list of runs".to_owned(),
                                cx,
                            )
                            .on_click(back),
                        )
                        .child(
                            button(
                                "undo",
                                if undone {
                                    "Already undone"
                                } else {
                                    "Undo run\u{2026}"
                                },
                                if undone {
                                    format!(
                                        "Run {number} was already undone; it cannot be undone again"
                                    )
                                } else {
                                    format!(
                                        "Undo run {number}: show what would be undone and kept, \
                                         then ask for confirmation"
                                    )
                                },
                                cx,
                            )
                            .disabled(undone)
                            .on_click(undo),
                        );
                }
            }
        }
        let close = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| view.close_runs(window, cx));
            }
        };
        let close_handle = self.review.runs.handle_for("close", cx);
        footer = footer.child(
            Button::new("proofread-runs-close")
                .small()
                .ghost()
                .label("Close")
                .accessibility_label("Close the list of plugin runs")
                .track_focus(&close_handle)
                .on_click(close),
        );
        let newest = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.runs().last())
            .map(|run| run.number);
        let focus = self.review.runs.focus.clone();
        dialog
            .title(title)
            .child(
                div()
                    .max_h(rems(30.))
                    .overflow_y_scrollbar()
                    .min_w_0()
                    .child(content),
            )
            .on_ok({
                let this = this.clone();
                move |_, window, cx| {
                    let focused = focus
                        .borrow()
                        .iter()
                        .find(|(_, handle)| handle.is_focused(window))
                        .map(|(name, _)| name.clone());
                    this.update(cx, |view, cx| {
                        let focused = focused.or_else(|| view.review.runs.focused(window));
                        match (view.review.runs.mode, focused.as_deref()) {
                            (_, Some("close")) => view.close_runs(window, cx),
                            (RunsMode::List, Some(name)) if name.starts_with("inspect/") => {
                                if let Ok(number) = name["inspect/".len()..].parse() {
                                    view.show_runs(RunsMode::Inspect(number), window, cx);
                                }
                            }
                            (RunsMode::List, _) => {
                                if let Some(number) = newest {
                                    view.show_runs(RunsMode::Inspect(number), window, cx);
                                }
                            }
                            (RunsMode::Inspect(_), Some("back")) => {
                                view.show_runs(RunsMode::List, window, cx)
                            }
                            (RunsMode::Inspect(number), _) => {
                                let undone = view
                                    .review
                                    .findings
                                    .draft()
                                    .and_then(|draft| draft.run(number))
                                    .is_some_and(|run| run.undone.is_some());
                                if !undone {
                                    view.show_runs(RunsMode::Undo(number), window, cx);
                                }
                            }
                            (RunsMode::Undo(number), Some("cancel")) => {
                                view.show_runs(RunsMode::Inspect(number), window, cx)
                            }
                            (RunsMode::Undo(number), _) => view.undo_run(number, window, cx),
                        }
                    });
                    false
                }
            })
            .footer(footer)
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    view.review.runs.dialog_open = false;
                    view.complete_deferred_close(cx);
                });
            })
    }

    /// The Plugin runs… button beside Analyzers… in the private draft's heading.
    pub(super) fn runs_button(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let count = self
            .review
            .findings
            .draft()
            .map_or(0, |draft| draft.runs().len());
        Button::new("proofread-draft-runs")
            .xsmall()
            .ghost()
            .label("Plugin runs\u{2026}")
            .accessibility_label(format!(
                "Plugin runs: inspect or undo what a trusted analyzer did, {count} kept"
            ))
            .tooltip(
                "Inspect what each plugin run did to this review and undo a run as one action. \
                 Ctrl+Alt+I",
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_runs(window, cx);
            }))
            .into_any_element()
    }
}
