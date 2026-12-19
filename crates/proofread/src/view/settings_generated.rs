//! The reviewer's own patterns for generated files.

use gpui_kit::Axis;
use gpui_kit::component::input::{
    IndentInline, InputEvent, OutdentInline, Textarea, TextareaState,
};
use gpui_kit::component::setting::SettingItem;
use proofread_generated::{check, patterns};
use proofread_preferences::{GENERATED_FILES, Keeping};

use super::settings_managed::Difference;
use super::settings_pages::{About, MANAGED_FILE, PREFERENCES_FILE, SettingsPages, title_of};
use super::*;

pub(super) const GENERATED_ROW: &str = "generated-files";

const FIELD: &str = "proofread-setting/generated-files";

const ROWS: usize = 3;
const MOST_ROWS: usize = 8;

pub(super) struct Patterns {
    field: Entity<TextareaState>,
    /// The text the field was last given, to tell a change elsewhere from what
    /// is being typed.
    given: String,
    /// What was typed was taken up, perhaps without its last empty lines.
    is_taken: bool,
    /// Why what is typed does not count.
    refused: Option<String>,
    _events: Subscription,
}

impl Patterns {
    pub(super) fn new(
        lines: &[String],
        window: &mut Window,
        cx: &mut Context<SettingsPages>,
    ) -> Self {
        let given = lines.join("\n");
        let field = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(ROWS, MOST_ROWS)
                .placeholder("dist/")
                .default_value(given.clone())
        });
        let events = cx.subscribe(&field, |this, _, event, cx| match event {
            InputEvent::PressEnter {
                secondary: true, ..
            } => {
                this.keep_patterns(cx);
                if this.patterns.refused.is_some() {
                    this.show_row(GENERATED_ROW.into(), cx);
                }
            }
            InputEvent::Blur => this.keep_patterns(cx),
            InputEvent::Change => {
                this.patterns.refused = None;
                cx.notify();
            }
            _ => {}
        });
        Self {
            field,
            given,
            is_taken: false,
            refused: None,
            _events: events,
        }
    }
}

/// The lines as they count: without blanks at their ends, or empty ones after
/// the last.
fn lines_of(text: &str) -> Vec<String> {
    let lines = text.trim_end().lines();
    lines.map(|line| line.trim().to_owned()).collect()
}

impl SettingsPages {
    pub(super) fn keep_patterns(&mut self, cx: &mut Context<Self>) {
        let typed = self.patterns.field.read(cx).value().to_string();
        if typed == self.patterns.given {
            return;
        }
        let lines = lines_of(&typed);
        if let Err(why) = check(&lines) {
            self.patterns.refused = Some(format!("What is typed does not count. {why}"));
            cx.notify();
            return;
        }
        self.patterns.is_taken = true;
        self.preferences.update(cx, |preferences, cx| {
            let keeping = preferences.layers().standing(&GENERATED_FILES).keeping;
            if lines.is_empty() && keeping == Keeping::Saved {
                preferences.reset(&GENERATED_FILES, cx);
            } else {
                preferences.set(&GENERATED_FILES, &lines, cx);
            }
        });
    }

    /// The field shows a list that was changed elsewhere.
    pub(super) fn follow_patterns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.preferences.read(cx).get(&GENERATED_FILES).join("\n");
        let is_taken = std::mem::take(&mut self.patterns.is_taken);
        let is_other = now != self.patterns.given;
        if !is_other && !is_taken {
            return;
        }
        self.patterns.given.clone_from(&now);
        if is_other {
            self.patterns.refused = None;
        }
        if self.patterns.field.read(cx).value() != now {
            self.patterns
                .field
                .update(cx, |field, cx| field.set_value(now, window, cx));
        }
    }

    pub(super) fn patterns_row(&self, cx: &App) -> SettingItem {
        let preferences = self.preferences.read(cx);
        let problem = self.patterns.refused.clone().or_else(|| {
            let why = check(&preferences.get(&GENERATED_FILES)).err()?;
            let from = match preferences.layers().standing(&GENERATED_FILES).keeping {
                Keeping::Managed => preferences.layers().managed_by().unwrap_or(MANAGED_FILE),
                _ => PREFERENCES_FILE,
            };
            Some(format!("{why} This is in {from}. The other lines count."))
        });
        let field = self.patterns.field.clone();
        let is_refused = problem.is_some();
        self.row(
            GENERATED_ROW,
            &GENERATED_FILES,
            About {
                help: "These start collapsed and still count. Lock files and other well-known \
                       names are built in. Write one pattern per line. Start a line with ! to \
                       keep matching files open."
                    .to_owned(),
                problem,
            },
            |lines| count_words(lines),
            move |_, _, cx| {
                let area = Textarea::new(&field)
                    .when(is_refused, |area| area.border_color(cx.theme().danger))
                    .small()
                    .font_family(cx.theme().mono_font_family.clone())
                    .aria_label(title_of(GENERATED_ROW));
                div()
                    .id(FIELD)
                    .test_support()
                    .w_full()
                    // No line of it is indented: Tab goes on to the next control.
                    .capture_action(|_: &IndentInline, window, cx| {
                        window.focus_next(cx);
                        cx.stop_propagation();
                    })
                    .capture_action(|_: &OutdentInline, window, cx| {
                        window.focus_prev(cx);
                        cx.stop_propagation();
                    })
                    .child(area)
                    .into_any_element()
            },
            cx,
        )
        // It grows, and paths are long.
        .layout(Axis::Vertical)
    }

    pub(super) fn patterns_difference(&self, cx: &App) -> Option<Difference> {
        self.difference_between(
            GENERATED_ROW,
            &GENERATED_FILES,
            |lines| count_words(lines),
            |declared, running| changed_words(declared, running),
            cx,
        )
    }
}

fn count_words(lines: &[String]) -> String {
    match patterns(lines) {
        0 => "No patterns".to_owned(),
        1 => "1 pattern".to_owned(),
        count => format!("{count} patterns"),
    }
}

/// What is different, as a whole list would be too long to compare.
fn changed_words(before: &[String], after: &[String]) -> String {
    let missing_in = |from: &[String], other: &[String]| -> Vec<String> {
        let lines = from.iter().filter(|line| !line.is_empty());
        lines
            .filter(|line| !other.contains(line))
            .cloned()
            .collect()
    };
    let said = [
        (missing_in(after, before), "added"),
        (missing_in(before, after), "left out"),
    ];
    let said: Vec<String> = said
        .into_iter()
        .filter(|(lines, _)| !lines.is_empty())
        .map(|(lines, done)| match lines.len() {
            1 => format!("{} {done}", lines[0]),
            count => format!("{} and {} more {done}", lines[0], count - 1),
        })
        .collect();
    if !said.is_empty() {
        return said.join(", ");
    }
    let in_order = |lines: &[String]| -> Vec<String> {
        let lines = lines.iter().filter(|line| !line.is_empty());
        lines.cloned().collect()
    };
    let (mut before, mut after) = (in_order(before), in_order(after));
    if before == after {
        return "with other empty lines".to_owned();
    }
    before.sort();
    after.sort();
    if before == after {
        "in another order".to_owned()
    } else {
        "with other repeated lines".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(of: &[&str]) -> Vec<String> {
        of.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn typed_lines_lose_only_what_says_nothing() {
        assert_eq!(
            lines_of(" dist/ \n\n# mine\n!a b\n\n  \n"),
            lines(&["dist/", "", "# mine", "!a b"])
        );
        assert_eq!(lines_of(" \n\n"), lines(&[]));
    }

    #[test]
    fn two_lists_are_told_apart_shortly() {
        let before = lines(&["dist/", "gen/", "*.snap"]);
        let words = |after: &[&str]| changed_words(&before, &lines(after));
        assert_eq!(words(&["dist/", "gen/", "*.snap", "api/"]), "api/ added");
        assert_eq!(words(&["dist/"]), "gen/ and 1 more left out");
        assert_eq!(
            words(&["a", "b", "c", "gen/", "*.snap"]),
            "a and 2 more added, dist/ left out"
        );
        assert_eq!(words(&["gen/", "dist/", "*.snap"]), "in another order");
        assert_eq!(
            words(&["dist/", "", "gen/", "*.snap"]),
            "with other empty lines"
        );
        assert_eq!(
            words(&["dist/", "gen/", "*.snap", "dist/"]),
            "with other repeated lines"
        );
        assert_eq!(count_words(&lines(&["# mine", "", "dist/"])), "1 pattern");
        assert_eq!(count_words(&before), "3 patterns");
        assert_eq!(count_words(&[]), "No patterns");
    }
}
