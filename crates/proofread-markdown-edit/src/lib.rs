use std::ops::Range;

/// A change to a field's text: `range` is replaced by `insert`, then the cursor
/// is put at `cursor`. Offsets are UTF-8 bytes into the text before the change,
/// except `cursor`, which is into the text after it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Edit {
    pub range: Range<usize>,
    pub insert: String,
    pub cursor: usize,
}

/// The edit Enter makes at `cursor` in `text` in place of a plain line break,
/// or `None` when a plain line break is right.
pub fn on_enter(text: &str, cursor: usize) -> Option<Edit> {
    let before = text.get(..cursor)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line = text[line_start..].split('\n').next().unwrap_or_default();
    let item = ListItem::parse(line)?;
    if cursor - line_start < item.content_start {
        return None;
    }
    let insert = format!("\n{}", item.next_marker());
    Some(Edit {
        range: cursor..cursor,
        cursor: cursor + insert.len(),
        insert,
    })
}

struct ListItem<'a> {
    indent: &'a str,
    marker: Marker,
    content_start: usize,
}

enum Marker {
    Bullet(char),
    Ordered { number: u32, delimiter: char },
}

impl<'a> ListItem<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let rest = line.trim_start_matches([' ', '\t']);
        let indent = &line[..line.len() - rest.len()];
        let (marker, after) = match rest.chars().next()? {
            bullet @ ('-' | '*' | '+') => (Marker::Bullet(bullet), &rest[1..]),
            _ => {
                let digits =
                    rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
                // CommonMark allows at most nine digits, which a u32 holds with room for one more.
                if !(1..=9).contains(&digits) {
                    return None;
                }
                let delimiter = rest[digits..].chars().next()?;
                if !matches!(delimiter, '.' | ')') {
                    return None;
                }
                let number = rest[..digits].parse().ok()?;
                (Marker::Ordered { number, delimiter }, &rest[digits + 1..])
            }
        };
        let content = after.strip_prefix(' ')?;
        Some(Self {
            indent,
            marker,
            content_start: line.len() - content.len(),
        })
    }

    fn next_marker(&self) -> String {
        let indent = self.indent;
        match self.marker {
            Marker::Bullet(bullet) => format!("{indent}{bullet} "),
            Marker::Ordered { number, delimiter } => format!("{indent}{}{delimiter} ", number + 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text after Enter at the `|` in `before`, with the cursor as `|`.
    fn enter(before: &str) -> Option<String> {
        let cursor = before.find('|').expect("a cursor");
        let text = before.replacen('|', "", 1);
        let edit = on_enter(&text, cursor)?;
        let mut after = text.clone();
        after.replace_range(edit.range, &edit.insert);
        after.insert(edit.cursor, '|');
        Some(after)
    }

    #[test]
    fn a_bullet_item_continues_with_the_same_bullet() {
        assert_eq!(enter("- one|").as_deref(), Some("- one\n- |"));
        assert_eq!(enter("* one|").as_deref(), Some("* one\n* |"));
        assert_eq!(enter("+ one|").as_deref(), Some("+ one\n+ |"));
    }

    #[test]
    fn a_numbered_item_continues_with_the_next_number_and_its_delimiter() {
        assert_eq!(enter("1. a|").as_deref(), Some("1. a\n2. |"));
        assert_eq!(enter("9) a|").as_deref(), Some("9) a\n10) |"));
        assert_eq!(
            enter("999999999. a|").as_deref(),
            Some("999999999. a\n1000000000. |")
        );
    }

    #[test]
    fn an_indented_item_keeps_its_indent() {
        assert_eq!(enter("- a\n  - b|").as_deref(), Some("- a\n  - b\n  - |"));
        assert_eq!(enter("\t3. c|").as_deref(), Some("\t3. c\n\t4. |"));
    }

    #[test]
    fn the_item_under_the_cursor_continues_not_the_last_line() {
        assert_eq!(enter("- a|\nplain").as_deref(), Some("- a\n- |\nplain"));
        assert_eq!(enter("- a\nplain|"), None);
    }

    #[test]
    fn enter_inside_an_item_splits_it() {
        assert_eq!(enter("- on|e").as_deref(), Some("- on\n- |e"));
        assert_eq!(enter("- |one").as_deref(), Some("- \n- |one"));
    }

    #[test]
    fn enter_before_the_item_text_is_a_plain_line_break() {
        assert_eq!(enter("|- one"), None);
        assert_eq!(enter("-| one"), None);
        assert_eq!(enter("  |- one"), None);
    }

    #[test]
    fn lines_that_are_not_list_items_are_a_plain_line_break() {
        for line in [
            "plain|",
            "|",
            "-no space|",
            "**bold**|",
            "---|",
            "1.no space|",
            "1 a|",
            "a. b|",
            "1234567890. ten digits|",
        ] {
            assert_eq!(enter(line), None, "{line:?}");
        }
    }

    #[test]
    fn offsets_are_bytes_and_text_before_the_cursor_may_be_any_script() {
        assert_eq!(enter("- æøå 🙂|").as_deref(), Some("- æøå 🙂\n- |"));
        assert_eq!(enter("æ\n1. ø|").as_deref(), Some("æ\n1. ø\n2. |"));
    }

    #[test]
    fn a_cursor_off_a_character_boundary_or_past_the_end_changes_nothing() {
        assert_eq!(on_enter("- æ", 3), None);
        assert_eq!(on_enter("- a", 4), None);
    }
}
