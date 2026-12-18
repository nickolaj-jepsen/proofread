mod format;
mod nesting;
mod spans;

pub use format::{Mark, on_paste, toggle};

pub use nesting::too_costly;

pub use spans::{Span, Style, spans};

use std::ops::Range;

/// A change to a field's text: `range` is replaced by `insert`, then the
/// selection is put at `anchor..cursor`. Offsets are UTF-8 bytes into the text
/// before the change, except `anchor` and `cursor`, which are into the text
/// after it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Edit {
    pub range: Range<usize>,
    pub insert: String,
    pub anchor: usize,
    pub cursor: usize,
}

impl Edit {
    fn new(range: Range<usize>, insert: String, cursor: usize) -> Self {
        Self {
            range,
            insert,
            anchor: cursor,
            cursor,
        }
    }
}

/// The edit Enter makes at `cursor` in `text` in place of a plain line break,
/// or `None` when a plain line break is right.
pub fn on_enter(text: &str, cursor: usize) -> Option<Edit> {
    if !text.is_char_boundary(cursor) || cursor > text.len() {
        return None;
    }
    let lines = Line::all(text);
    let line = lines
        .iter()
        .find(|line| line.start <= cursor && cursor <= line.end)?;
    if line.inside_fence {
        return None;
    }
    let text_of_line = &text[line.start..line.end];
    if let Some(fence) = line.opens {
        let unclosed = lines
            .last()
            .is_some_and(|last| last.fence_open_after == Some(line.start));
        if cursor == line.end && unclosed {
            let indent = &text_of_line[..fence.indent];
            let closing = fence.character.to_string().repeat(fence.length);
            let insert = format!("\n{indent}\n{indent}{closing}");
            return Some(Edit::new(cursor..cursor, insert, cursor + 1 + indent.len()));
        }
        return None;
    }
    let item = ListItem::parse(text_of_line)?;
    if cursor - line.start < item.content_start {
        return None;
    }
    if text_of_line[item.content_start..].trim().is_empty() {
        return Some(Edit::new(line.start..line.end, String::new(), line.start));
    }
    let marker = item.next_marker();
    let mut insert = format!("\n{marker}");
    let cursor_after = cursor + insert.len();
    let mut end = cursor;
    if let Marker::Ordered { number, delimiter } = item.marker {
        // Items below that already count on from this one move up by one.
        let mut expected = number + 1;
        let mut renumbered = Vec::new();
        let rest = lines.iter().filter(|later| later.start > line.end);
        for later in rest {
            let later_text = &text[later.start..later.end];
            if later.inside_fence || later.opens.is_some() {
                continue;
            }
            if later_text.trim().is_empty() {
                continue;
            }
            match ListItem::parse(later_text) {
                Some(next) if next.indent == item.indent => match next.marker {
                    Marker::Ordered {
                        number: found,
                        delimiter: found_delimiter,
                    } if found_delimiter == delimiter => {
                        if renumbered.is_empty() && found != expected {
                            break;
                        }
                        let digits = later.start + next.indent.len();
                        renumbered.push((digits..digits + found.to_string().len(), expected + 1));
                        expected += 1;
                    }
                    _ => break,
                },
                Some(next) if next.indent.len() > item.indent.len() => {}
                None if indent_of(later_text) > item.indent.len() => {}
                _ => break,
            }
        }
        if let Some((last, _)) = renumbered.last() {
            end = last.end;
            let mut at = cursor;
            for (digits, number) in &renumbered {
                insert.push_str(&text[at..digits.start]);
                insert.push_str(&number.to_string());
                at = digits.end;
            }
        }
    }
    Some(Edit::new(cursor..end, insert, cursor_after))
}

/// The edit Tab makes with `selection` in `text` when it covers list items:
/// each is indented one level. `None` when a line is not a list item.
pub fn on_indent(text: &str, selection: Range<usize>) -> Option<Edit> {
    reindent(text, selection, true)
}

/// The edit Shift+Tab makes with `selection` in `text` when it covers list
/// items: each is outdented one level. `None` when a line is not a list item or
/// no item has an indent to remove.
pub fn on_outdent(text: &str, selection: Range<usize>) -> Option<Edit> {
    reindent(text, selection, false)
}

const INDENT: &str = "  ";

fn reindent(text: &str, selection: Range<usize>, deeper: bool) -> Option<Edit> {
    if selection.start > selection.end
        || selection.end > text.len()
        || !text.is_char_boundary(selection.start)
        || !text.is_char_boundary(selection.end)
    {
        return None;
    }
    let lines = Line::all(text);
    let covered: Vec<&Line> = lines
        .iter()
        .filter(|line| {
            line.end >= selection.start
                && (line.start < selection.end || line.start == selection.start)
        })
        .collect();
    if covered.is_empty()
        || covered
            .iter()
            .any(|line| line.inside_fence || ListItem::parse(&text[line.start..line.end]).is_none())
    {
        return None;
    }
    let first = covered.first()?.start;
    let last = covered.last()?.end;
    let mut changed = String::new();
    // Per covered line, its start and how many bytes the change adds or removes there.
    let mut amounts: Vec<(usize, usize)> = Vec::new();
    for (index, line) in covered.iter().enumerate() {
        let line_text = &text[line.start..line.end];
        if index > 0 {
            changed.push('\n');
        }
        if deeper {
            changed.push_str(INDENT);
            changed.push_str(line_text);
            amounts.push((line.start, INDENT.len()));
        } else {
            let removed = if line_text.starts_with('\t') {
                1
            } else {
                line_text
                    .bytes()
                    .take(INDENT.len())
                    .take_while(|byte| *byte == b' ')
                    .count()
            };
            changed.push_str(&line_text[removed..]);
            amounts.push((line.start, removed));
        }
    }
    let moved = |offset: usize| -> usize {
        let at = amounts
            .partition_point(|(start, _)| *start <= offset)
            .max(1)
            - 1;
        let before: usize = amounts[..at].iter().map(|(_, amount)| amount).sum();
        let (start, amount) = amounts[at];
        if deeper {
            offset + before + amount
        } else {
            offset - before - amount.min(offset - start)
        }
    };
    let (anchor, cursor) = (moved(selection.start), moved(selection.end));
    if changed == text[first..last] {
        return None;
    }
    let mut edit = Edit::new(first..last, changed, cursor);
    edit.anchor = anchor;
    Some(edit)
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

#[derive(Clone, Copy)]
struct Fence {
    character: char,
    length: usize,
    indent: usize,
}

/// A line of the text and what a fenced code block makes of it.
struct Line {
    start: usize,
    end: usize,
    /// The line is part of a fenced code block after its opening line
    /// (including the closing line).
    inside_fence: bool,
    /// The line opens a fenced code block.
    opens: Option<Fence>,
    /// After this line, the fence opened on the line starting at this offset
    /// is still open.
    fence_open_after: Option<usize>,
}

impl Line {
    fn all(text: &str) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut open: Option<(Fence, usize)> = None;
        let mut start = 0;
        for line_text in text.split('\n') {
            let end = start + line_text.len();
            let mut line = Line {
                start,
                end,
                inside_fence: false,
                opens: None,
                fence_open_after: None,
            };
            match open {
                Some((fence, _)) => {
                    line.inside_fence = true;
                    if closes(line_text, fence) {
                        open = None;
                    }
                }
                None => {
                    if let Some(fence) = opening(line_text) {
                        line.opens = Some(fence);
                        open = Some((fence, start));
                    }
                }
            }
            line.fence_open_after = open.map(|(_, at)| at);
            lines.push(line);
            start = end + 1;
        }
        lines
    }
}

fn opening(line: &str) -> Option<Fence> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let character = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = rest.chars().take_while(|c| *c == character).count();
    if length < 3 || (character == '`' && rest[length..].contains('`')) {
        return None;
    }
    Some(Fence {
        character,
        length,
        indent,
    })
}

fn closes(line: &str, fence: Fence) -> bool {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    let run = rest.chars().take_while(|c| *c == fence.character).count();
    indent <= 3 && run >= fence.length && rest[run..].trim().is_empty()
}

struct ListItem<'a> {
    indent: &'a str,
    marker: Marker,
    task: bool,
    content_start: usize,
}

enum Marker {
    Bullet(char),
    Ordered { number: u32, delimiter: char },
}

impl<'a> ListItem<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        if is_thematic_break(line) {
            return None;
        }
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
        let mut content = after.strip_prefix(' ')?;
        let task = ["[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|checkbox| content.strip_prefix(checkbox));
        if let Some(after_checkbox) = task {
            content = after_checkbox;
        }
        Some(Self {
            indent,
            marker,
            task: task.is_some(),
            content_start: line.len() - content.len(),
        })
    }

    fn next_marker(&self) -> String {
        let indent = self.indent;
        let checkbox = if self.task { "[ ] " } else { "" };
        match self.marker {
            Marker::Bullet(bullet) => format!("{indent}{bullet} {checkbox}"),
            Marker::Ordered { number, delimiter } => {
                format!("{indent}{}{delimiter} {checkbox}", number + 1)
            }
        }
    }
}

/// Three or more of one of `-`, `*`, `_`, with only blanks between.
fn is_thematic_break(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !matches!(c, ' ' | '\t'));
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    let mut count = 1;
    for mark in marks {
        if mark != first {
            return false;
        }
        count += 1;
    }
    count >= 3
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

    #[test]
    fn an_empty_item_ends_the_list() {
        assert_eq!(enter("- one\n- |").as_deref(), Some("- one\n|"));
        assert_eq!(enter("1. a\n2. |").as_deref(), Some("1. a\n|"));
        assert_eq!(enter("  - a\n  - |").as_deref(), Some("  - a\n|"));
        assert_eq!(enter("- [ ] |").as_deref(), Some("|"));
        assert_eq!(enter("- |").as_deref(), Some("|"));
    }

    #[test]
    fn a_task_item_continues_as_an_unchecked_task() {
        assert_eq!(enter("- [ ] a|").as_deref(), Some("- [ ] a\n- [ ] |"));
        assert_eq!(enter("- [x] a|").as_deref(), Some("- [x] a\n- [ ] |"));
        assert_eq!(enter("1. [X] a|").as_deref(), Some("1. [X] a\n2. [ ] |"));
        assert_eq!(enter("- [ ]no space|"), Some("- [ ]no space\n- |".into()));
    }

    #[test]
    fn a_thematic_break_is_not_a_list_item() {
        for line in [
            "* * *|", "- - -|", "- ---|", "***|", "_ _ _|", "  - - -|", "- --|",
        ] {
            assert_eq!(enter(line), None, "{line:?}");
        }
        assert_eq!(enter("- --a|").as_deref(), Some("- --a\n- |"));
        assert_eq!(enter("- - a|").as_deref(), Some("- - a\n- |"));
    }

    #[test]
    fn items_below_a_new_numbered_item_move_up_in_one_edit() {
        assert_eq!(
            enter("1. a|\n2. b\n3. c").as_deref(),
            Some("1. a\n2. |\n3. b\n4. c")
        );
        let edit = on_enter("1. a\n2. b\n3. c", 4).unwrap();
        assert_eq!(edit.range, 4..11);
        assert_eq!(
            enter("1. a|\n   - sub\n2. b\n\n3. c\nafter\n4. d").as_deref(),
            Some("1. a\n2. |\n   - sub\n3. b\n\n4. c\nafter\n4. d")
        );
        assert_eq!(enter("9. a|\n10. b").as_deref(), Some("9. a\n10. |\n11. b"));
        assert_eq!(enter("1. æ|\n2. ø").as_deref(), Some("1. æ\n2. |\n3. ø"));
    }

    #[test]
    fn numbers_that_do_not_count_on_from_the_item_are_left_alone() {
        assert_eq!(enter("1. a|\n1. b").as_deref(), Some("1. a\n2. |\n1. b"));
        assert_eq!(enter("1. a|\n- b").as_deref(), Some("1. a\n2. |\n- b"));
        assert_eq!(enter("1. a|\n2) b").as_deref(), Some("1. a\n2. |\n2) b"));
        assert_eq!(
            enter("  1. a|\n2. b").as_deref(),
            Some("  1. a\n  2. |\n2. b")
        );
    }

    #[test]
    fn inside_a_fenced_block_enter_is_a_plain_line_break() {
        assert_eq!(enter("```\n- x|\n```"), None);
        assert_eq!(enter("```\n- x|"), None);
        assert_eq!(enter("~~~\n1. x|\n~~~"), None);
        assert_eq!(enter("```\n```|"), None);
        assert_eq!(
            enter("```\n- x\n```\n- y|").as_deref(),
            Some("```\n- x\n```\n- y\n- |")
        );
        assert!(enter("```\n- x|\n````\n- y").is_none());
    }

    #[test]
    fn an_opening_fence_gets_its_closing_fence() {
        assert_eq!(enter("```|").as_deref(), Some("```\n|\n```"));
        assert_eq!(enter("```rust|").as_deref(), Some("```rust\n|\n```"));
        assert_eq!(enter("~~~|").as_deref(), Some("~~~\n|\n~~~"));
        assert_eq!(enter("````|").as_deref(), Some("````\n|\n````"));
        assert_eq!(enter("  ```|").as_deref(), Some("  ```\n  |\n  ```"));
        assert_eq!(enter("a\n```|\nb").as_deref(), Some("a\n```\n|\n```\nb"));
        assert_eq!(enter("```æø|").as_deref(), Some("```æø\n|\n```"));
    }

    #[test]
    fn a_fence_that_is_already_closed_or_not_a_fence_is_a_plain_line_break() {
        assert_eq!(enter("```|\ncode\n```"), None);
        assert_eq!(enter("``|`"), None);
        assert_eq!(enter("``|"), None);
        assert_eq!(enter("```a`b|"), None);
        assert_eq!(enter("    ```|"), None);
    }

    /// The text after Tab (`deeper`) or Shift+Tab over the selection between
    /// the two `|`s (or at the one), with the selection kept as `|`s.
    fn reindent_marked(before: &str, deeper: bool) -> Option<String> {
        let anchor = before.find('|').expect("a cursor");
        let text = before.replacen('|', "", 1);
        let cursor = text[anchor..].find('|').map_or(anchor, |at| anchor + at);
        let text = text.replacen('|', "", 1);
        let selection = anchor..cursor;
        let edit = if deeper {
            on_indent(&text, selection)
        } else {
            on_outdent(&text, selection)
        }?;
        let mut after = text.clone();
        after.replace_range(edit.range, &edit.insert);
        after.insert(edit.cursor, '|');
        if edit.anchor != edit.cursor {
            after.insert(edit.anchor, '|');
        }
        Some(after)
    }

    #[test]
    fn tab_indents_a_list_line_and_shift_tab_outdents_it() {
        assert_eq!(reindent_marked("- b|", true).as_deref(), Some("  - b|"));
        assert_eq!(
            reindent_marked("a\n- |b", true).as_deref(),
            Some("a\n  - |b")
        );
        assert_eq!(reindent_marked("  - b|", false).as_deref(), Some("- b|"));
        assert_eq!(reindent_marked("\t- b|", false).as_deref(), Some("- b|"));
        assert_eq!(
            reindent_marked("    - b|", false).as_deref(),
            Some("  - b|")
        );
        assert_eq!(reindent_marked(" - b|", false).as_deref(), Some("- b|"));
        assert_eq!(reindent_marked(" |- b", false).as_deref(), Some("|- b"));
        assert_eq!(
            reindent_marked("1. æ🙂|", true).as_deref(),
            Some("  1. æ🙂|")
        );
    }

    #[test]
    fn shift_tab_on_an_item_at_the_margin_is_left_to_the_field() {
        assert_eq!(on_outdent("- b", 3..3), None);
        assert!(on_outdent("- a\n  - b", 0..9).is_some());
    }

    #[test]
    fn a_selection_over_several_items_moves_them_together() {
        assert_eq!(
            reindent_marked("- a\n- |b\n- c|\n- d", true).as_deref(),
            Some("- a\n  - |b\n  - c|\n- d")
        );
        assert_eq!(
            reindent_marked("  - |a\n  - b\n|  - c", false).as_deref(),
            Some("- |a\n- b\n|  - c")
        );
    }

    #[test]
    fn tab_off_a_list_line_or_in_a_fence_is_left_to_the_field() {
        assert_eq!(reindent_marked("plain|", true), None);
        assert_eq!(reindent_marked("- a\n|plain|", true), None);
        assert_eq!(reindent_marked("```\n- a|\n```", true), None);
        assert_eq!(reindent_marked("* * *|", true), None);
        assert_eq!(on_indent("- a", 4..4), None);
    }
}
