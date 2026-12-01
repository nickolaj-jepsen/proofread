//! The Plugin runs view of the list column, and what the "more" menu shows of
//! it.
//!
//! The view is one column of three parts: one line of what the last run said,
//! the analyzers the loaded plugins provide (each with its Run button), and the
//! runs kept with the review. Inspecting a run and the undo preview replace the
//! runs in the same column and have a way back. The palette's **Run an
//! analyzer…** and **Plugin runs…** both open this view; the first also puts the
//! keyboard on the first analyzer's Run.
//!
//! While a run is going, or ended while the view was not open, the "more" menu
//! says so in its accessible name and carries a mark, so it shows from the other
//! tabs.

use gpui_kit::{
    ElementId, InteractiveElement as _, ParentElement as _, Role, Styled as _, TestSupportExt as _,
    div,
};

use super::column::ColumnTab;
use super::runs::RunsMode;
use super::*;

impl Proofread {
    /// Open the Plugin runs view and put the keyboard on its first control.
    pub(super) fn open_plugin_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        if self.review.column.tab != ColumnTab::PluginRuns {
            self.review.runs.mode = RunsMode::List;
        }
        if self.narrow_review(window, cx) {
            // No column here: the view opens over the diff.
            self.open_narrow_list(ColumnTab::PluginRuns, window, cx);
        } else {
            self.set_column_tab(ColumnTab::PluginRuns, cx);
        }
        self.focus_runs(window, cx);
        cx.notify();
    }

    /// The body of the Plugin runs tab.
    pub(super) fn plugin_runs_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .p_3()
            .overflow_y_scrollbar();
        if let Some(status) = self.render_analyzer_status(cx) {
            body = body.child(status);
        }
        // Inspecting or undoing a run is the whole view: the analyzers wait.
        if self.review.runs.mode == RunsMode::List {
            body = body.child(self.analyzers_section(cx));
        }
        let (runs, actions) = self.runs_section(cx);
        div()
            .id("proofread-plugin-runs-tab")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(body.child(runs))
            // The way back and the way on stay in view while the run scrolls.
            .children(actions.map(|actions| {
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(actions)
            }))
            .into_any_element()
    }

    /// One line of what the last run said: a failure is announced as an alert.
    fn render_analyzer_status(&self, cx: &App) -> Option<AnyElement> {
        let (text, alert) = self.review.analyzers.status()?.clone();
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-analyzer-status")
                .role(if alert { Role::Alert } else { Role::Status })
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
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

    /// What the "more" menu says of runs, in words: `None` when nothing is going
    /// and nothing ended unseen.
    pub(super) fn plugin_runs_activity(&self) -> Option<String> {
        let (running, unseen) = self.review.analyzers.activity();
        let mut parts = Vec::new();
        if running > 0 {
            parts.push(format!(
                "{running} plugin {} running",
                if running == 1 { "run" } else { "runs" }
            ));
        }
        if unseen > 0 {
            parts.push(format!(
                "{unseen} plugin run {} not seen",
                if unseen == 1 { "result" } else { "results" }
            ));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// How many plugin runs need the reviewer's eye: those going and the
    /// results not yet seen.
    pub(super) fn plugin_runs_count(&self) -> usize {
        let (running, unseen) = self.review.analyzers.activity();
        running + unseen
    }

    /// The count on the "more" menu's button while runs need the reviewer's
    /// eye, with the words in its accessible name.
    pub(super) fn plugin_runs_mark(&self, cx: &App) -> Option<AnyElement> {
        let words = self.plugin_runs_activity()?;
        let theme = cx.theme();
        Some(
            div()
                .id(ElementId::Name("proofread-list-more-mark".into()))
                .role(Role::Status)
                .test_support()
                .aria_label(format!("{} · {words}", self.plugin_runs_count()))
                .absolute()
                .top_0()
                .right_0()
                .px_1()
                .rounded_full()
                .bg(theme.primary)
                .text_color(theme.primary_foreground)
                .text_xs()
                .child(self.plugin_runs_count().to_string())
                .into_any_element(),
        )
    }
}
