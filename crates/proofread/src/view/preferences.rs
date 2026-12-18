use proofread_preferences::{COVERAGE, THEME};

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
    }
}
