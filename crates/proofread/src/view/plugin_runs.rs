use gpui_kit::{ElementId, Role, div};

use super::column::ColumnTab;
use super::runs::RunsMode;
use super::*;

impl Proofread {
    pub(super) fn open_plugin_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        if self.review.column.tab != ColumnTab::PluginRuns {
            self.review.runs.mode = RunsMode::List;
        }
        self.show_list(ColumnTab::PluginRuns, window, cx);
        self.focus_runs(window, cx);
        cx.notify();
    }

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
            .children(actions.map(|actions| {
                div()
                    .flex_shrink_0()
                    .px(proofread_theme::INSET)
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(actions)
            }))
            .into_any_element()
    }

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
                .text_size(proofread_theme::SMALL)
                .text_color(if alert {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(text)
                .into_any_element(),
        )
    }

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

    pub(super) fn plugin_runs_count(&self) -> usize {
        let (running, unseen) = self.review.analyzers.activity();
        running + unseen
    }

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
                .text_size(proofread_theme::SMALL)
                .child(self.plugin_runs_count().to_string())
                .into_any_element(),
        )
    }
}
