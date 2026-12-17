const MAX_MESSAGE_CHARS: usize = 600;

pub(crate) fn message_of(error: &anyhow::Error) -> String {
    first_line(&format!("{error:#}"))
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !is_frame(line))
        .unwrap_or("the plugin raised an error");
    let line = line.strip_prefix("Error: ").unwrap_or(line);
    if line.chars().count() > MAX_MESSAGE_CHARS {
        let mut cut: String = line.chars().take(MAX_MESSAGE_CHARS).collect();
        cut.push('\u{2026}');
        cut
    } else {
        line.to_owned()
    }
}

fn is_frame(line: &str) -> bool {
    line.starts_with("at ") && line.contains(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_line_of_the_message_is_told_and_no_stack_or_path() {
        let raw = "it told me to fail\n    at analyze (/tmp/x/bundled/p/main.js:203:17)\n    at <anonymous> (/tmp/x/bundled/p/main.js:224:37)";
        assert_eq!(first_line(raw), "it told me to fail");
        let raw = "Error: unsupported comparison contract 2\n    at f (/home/u/p/main.js:1:1)";
        assert_eq!(first_line(raw), "unsupported comparison contract 2");
    }

    #[test]
    fn a_long_message_is_bounded_and_an_empty_one_still_says_something() {
        let long = "x".repeat(MAX_MESSAGE_CHARS + 100);
        let told = first_line(&long);
        assert_eq!(told.chars().count(), MAX_MESSAGE_CHARS + 1);
        assert!(told.ends_with('\u{2026}'));
        assert_eq!(
            first_line("   at f (/a/b.js:1:1)"),
            "the plugin raised an error"
        );
        assert_eq!(first_line(""), "the plugin raised an error");
    }
}
