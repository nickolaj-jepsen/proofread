use proofread_preferences::{COVERAGE, THEME, UNCHANGED_LINES, WRAP_LINES};

use super::*;

impl Proofread {
    /// Runs on every change to a setting, so each takes effect at once.
    pub(super) fn apply_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preferences = self.preferences.read(cx);
        let theme = crate::preferences::appearance(preferences.get(&THEME));
        let text = preferences.text();
        let mode = preferences.get(&COVERAGE);
        proofread_theme::set_appearance(theme, window, cx);
        if self.text != text {
            text.apply(cx);
            self.text = text;
        }
        if self.review.coverage.set_mode(mode) {
            self.sync_coverage(cx);
        }
        self.apply_reading_preferences(cx);
        if self.handoff_is_stale(cx) {
            self.advance_handoff(window, cx);
        }
        cx.notify();
    }

    pub(super) fn apply_reading_preferences(&mut self, cx: &mut Context<Self>) {
        let preferences = self.preferences.read(cx);
        let wrap = preferences.get(&WRAP_LINES);
        let lines = preferences.get(&UNCHANGED_LINES).count();
        self.detail.update(cx, |detail, cx| {
            detail.set_wrap(wrap, cx);
            detail.set_context_lines(lines, cx);
        });
    }
}
