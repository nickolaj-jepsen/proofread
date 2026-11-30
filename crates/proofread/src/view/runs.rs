//! Inspecting and undoing a plugin run, in the Plugin runs view of the list
//! column.
//!
//! The view lists every run kept with the draft of the review on screen, newest
//! first. **Inspect** opens one run in the same column and shows its effects one
//! by one with their state now, and **Undo run…** shows exactly what will be
//! undone and what will be kept, and why, before one explicit confirmation. An
//! undo reverses only what is still attributable to the run and untouched since;
//! it never selects, submits or exports anything, and it never reads or changes a
//! publication record, so it cannot imply that anything was taken back from
//! GitHub.
//!
//! Each of the three states has its own buttons in the column, with a way back:
//! Back to runs from Inspect, Cancel from the undo preview. Nothing is undone by
//! leaving the view.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    ClickEvent, ElementId, InteractiveElement as _, ParentElement as _, Role, Styled as _,
    TestSupportExt as _, div,
};
use proofread_review::{CoverageMode, FileId, ReviewDraft};

use super::*;
use crate::coverage::now;
use crate::findings::{Finish, past};
use crate::runs::{self, Plan, Step, World};

/// What the runs part of the view shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunsMode {
    List,
    Inspect(u64),
    Undo(u64),
}

/// What the workspace remembers about the runs part of the view.
pub(super) struct RunsUi {
    pub(super) mode: RunsMode,
    /// What the last undo could not do, shown in the view until it changes.
    problem: Vec<String>,
    focus: Rc<RefCell<Vec<(String, FocusHandle)>>>,
}

impl RunsUi {
    pub(super) fn new() -> Self {
        Self {
            mode: RunsMode::List,
            problem: Vec::new(),
            focus: Rc::default(),
        }
    }

    /// Show the list again, because the review that was inspected is gone.
    pub(super) fn reset(&mut self) {
        self.mode = RunsMode::List;
        self.problem.clear();
    }

    pub(super) fn handle_for(&self, name: &str, cx: &mut App) -> FocusHandle {
        let mut handles = self.focus.borrow_mut();
        if let Some((_, handle)) = handles.iter().find(|(held, _)| held == name) {
            return handle.clone();
        }
        let handle = cx.focus_handle().tab_stop(true);
        handles.push((name.to_owned(), handle.clone()));
        handle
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

    pub(super) fn show_runs(
        &mut self,
        mode: RunsMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review.runs.mode = mode;
        self.review.runs.problem.clear();
        self.focus_runs(window, cx);
        cx.notify();
    }

    /// Put the keyboard on the primary control of what the view shows: the
    /// first analyzer's Run, else the newest run's Inspect, in the list.
    pub(super) fn focus_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = match self.review.runs.mode {
            RunsMode::List => {
                if let Some(first) = self.available_analyzers(cx).first() {
                    let handle = self.review.analyzers.handle_for(first.id(), cx);
                    handle.focus(window, cx);
                    return;
                }
                let newest = self
                    .review
                    .findings
                    .draft()
                    .and_then(|draft| draft.runs().last())
                    .map(|run| format!("inspect/{}", run.number));
                let Some(name) = newest else {
                    self.history_focus.focus(window, cx);
                    return;
                };
                name
            }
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

    pub(super) fn text_line(
        id: String,
        text: String,
        muted: bool,
        cx: &App,
    ) -> gpui_kit::AnyElement {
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

    /// The runs part of the Plugin runs view: the list of runs kept with the
    /// review, or one run inspected, or the undo preview of one; and, for the
    /// last two, the buttons that go back or go on, which stay in view.
    pub(super) fn runs_section(&self, cx: &mut Context<Self>) -> (AnyElement, Option<AnyElement>) {
        let mode = self.review.runs.mode;
        let mut content = div()
            .id("proofread-runs")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0();
        let button = |name: &str, label: &str, access: String, cx: &mut Context<Self>| {
            let handle = self.review.runs.handle_for(name, cx);
            Button::new(ElementId::Name(format!("proofread-runs-{name}").into()))
                .small()
                .outline()
                .label(label.to_owned())
                .accessibility_label(access)
                .track_focus(&handle)
        };
        let view = cx.entity();
        let to = move |mode: RunsMode| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.show_runs(mode, window, cx));
            }
        };
        let mut actions: Option<AnyElement> = None;
        let no_review = self.review.findings.draft().is_none();
        match mode {
            RunsMode::List => {
                content = content
                    .child(
                        div()
                            .id("proofread-runs-heading")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label("Runs")
                            .text_sm()
                            .font_semibold()
                            .child("Runs"),
                    )
                    .child(Self::text_line(
                        "proofread-runs-note".to_owned(),
                        format!(
                            "Every run of a trusted analyzer on this review, newest first. \
                             Inspect shows what a run did and where each effect stands now; Undo \
                             run reverses what is still its own as one action. Nothing here \
                             changes anything on {}.",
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
                            "No plugin has run on this review yet. Press an analyzer's Run."
                                .to_owned()
                        },
                        true,
                        cx,
                    ));
                }
                for run in rows {
                    let number = run.number;
                    let row_text = runs::row(&run);
                    let inspect_button = button(
                        &format!("inspect/{number}"),
                        "Inspect",
                        format!("Inspect run {number} of {}", run.title),
                        cx,
                    )
                    .on_click(to(RunsMode::Inspect(number)));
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
                    content = content.child(Self::text_line(
                        "proofread-runs-missing".to_owned(),
                        "That run is no longer kept.".to_owned(),
                        true,
                        cx,
                    ));
                    let back = button(
                        "back",
                        "Back to runs",
                        "Back to the list of runs".to_owned(),
                        cx,
                    )
                    .on_click(to(RunsMode::List));
                    return (content.into_any_element(), Some(back.into_any_element()));
                };
                if let RunsMode::Undo(_) = mode {
                    let plan = self.undo_plan(number, cx).unwrap_or_default();
                    let off = self.review.coverage.mode() == CoverageMode::Off;
                    content = content
                        .child(
                            div()
                                .id("proofread-undo-heading")
                                .role(Role::Heading)
                                .test_support()
                                .aria_label(format!("Undo run {number} of {}?", run.title))
                                .text_sm()
                                .font_semibold()
                                .child(format!("Undo run {number} of {}?", run.title)),
                        )
                        .child(Self::text_line(
                            "proofread-undo-intro".to_owned(),
                            "This is one action: it reverses together everything below that is \
                             still attributable to this run and that you have not touched since. \
                             It never selects, submits or exports anything, and it does not \
                             change your own work or any other run."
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
                                 coverage; you will not see them go until you turn coverage back \
                                 on.",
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
                    let confirm = cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.undo_run(number, window, cx)
                    });
                    actions = Some(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button(
                                    "cancel",
                                    "Cancel",
                                    "Cancel: go back to the run without undoing anything"
                                        .to_owned(),
                                    cx,
                                )
                                .on_click(to(RunsMode::Inspect(number))),
                            )
                            .child(
                                button(
                                    "confirm",
                                    "Undo run",
                                    format!(
                                        "Undo run {number}: reverse what is listed as undone, in \
                                         one action"
                                    ),
                                    cx,
                                )
                                .disabled(plan.is_empty())
                                .on_click(confirm),
                            )
                            .into_any_element(),
                    );
                } else {
                    content = content.child(
                        div()
                            .id("proofread-inspect-heading")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label(inspection.heading.clone())
                            .text_sm()
                            .font_semibold()
                            .child(inspection.heading.clone()),
                    );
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
                    let undone = run.undone.is_some();
                    actions = Some(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button(
                                    "back",
                                    "Back to runs",
                                    "Back to the list of runs".to_owned(),
                                    cx,
                                )
                                .on_click(to(RunsMode::List)),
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
                                            "Run {number} was already undone; it cannot be \
                                             undone again"
                                        )
                                    } else {
                                        format!(
                                            "Undo run {number}: show what would be undone and \
                                             kept, then ask for confirmation"
                                        )
                                    },
                                    cx,
                                )
                                .disabled(undone)
                                .on_click(to(RunsMode::Undo(number))),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        (content.into_any_element(), actions)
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
                 Opens Plugin runs in the list column",
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_plugin_runs(window, cx);
            }))
            .into_any_element()
    }
}
