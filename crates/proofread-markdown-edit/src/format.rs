use crate::Edit;
use std::ops::Range;

/// The Markdown mark a shortcut writes around words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Code,
}

impl Mark {
    fn marker(self) -> &'static str {
        match self {
            Self::Bold => "**",
            Self::Italic => "_",
            Self::Code => "`",
        }
    }
}

/// The edit that wraps `selection` of `text` in `mark`, or takes the mark off
/// when the selection is already marked, inside it or just outside it. With no
/// selection the word at the cursor stands in; with no word either, an empty
/// pair is written and the cursor put between. `None` when the selection is
/// not on character boundaries or runs past the text.
pub fn toggle(text: &str, selection: Range<usize>, mark: Mark) -> Option<Edit> {
    let (start, end) = (
        selection.start.min(selection.end),
        selection.start.max(selection.end),
    );
    if end > text.len() || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return None;
    }
    let marker = mark.marker();
    let m = marker.len();
    let (start, end) = if start == end {
        word_around(text, start)
    } else {
        (start, end)
    };
    if start == end {
        let insert = format!("{marker}{marker}");
        return Some(Edit::new(start..end, insert, start + m));
    }
    let selected = &text[start..end];
    if selected.len() >= 2 * m && selected.starts_with(marker) && selected.ends_with(marker) {
        let inner = &selected[m..selected.len() - m];
        return Some(selecting(start..end, inner.to_owned(), start));
    }
    if text[..start].ends_with(marker) && text[end..].starts_with(marker) {
        return Some(selecting(
            start - m..end + m,
            selected.to_owned(),
            start - m,
        ));
    }
    let mut edit = selecting(start..end, format!("{marker}{selected}{marker}"), start + m);
    edit.cursor = start + m + selected.len();
    Some(edit)
}

/// The edit that pastes `pasted` over `selection` of `text` as the target of a
/// link made of the selected words, when `pasted` is one web address and
/// something on one line is selected. `None` leaves the paste to the field.
pub fn on_paste(text: &str, selection: Range<usize>, pasted: &str) -> Option<Edit> {
    let (start, end) = (
        selection.start.min(selection.end),
        selection.start.max(selection.end),
    );
    if start == end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return None;
    }
    let url = pasted.trim();
    let address = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    if address.is_empty()
        || url
            .chars()
            .any(|c| c.is_whitespace() || c == '(' || c == ')')
    {
        return None;
    }
    let words = &text[start..end];
    if words.contains('\n') || words.contains('[') || words.contains(']') {
        return None;
    }
    let insert = format!("[{words}]({url})");
    let cursor = start + insert.len();
    Some(Edit::new(start..end, insert, cursor))
}

fn selecting(range: Range<usize>, insert: String, anchor: usize) -> Edit {
    let cursor = anchor + insert.len();
    Edit {
        range,
        insert,
        anchor,
        cursor,
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// The word touching `cursor`, as a byte range; empty when none touches it.
fn word_around(text: &str, cursor: usize) -> (usize, usize) {
    let start = text[..cursor]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(cursor, |(at, _)| at);
    let end = text[cursor..]
        .char_indices()
        .find(|(_, c)| !is_word(*c))
        .map_or(text.len(), |(at, _)| cursor + at);
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, edit: &Edit) -> (String, Range<usize>) {
        let mut out = text.to_owned();
        out.replace_range(edit.range.clone(), &edit.insert);
        (out, edit.anchor..edit.cursor)
    }

    fn toggled(text: &str, selection: Range<usize>, mark: Mark) -> (String, String) {
        let edit = toggle(text, selection, mark).expect("an edit");
        let (out, selected) = apply(text, &edit);
        let selected = out[selected].to_owned();
        (out, selected)
    }

    #[test]
    fn a_selection_is_wrapped_and_stays_selected_without_the_marks() {
        assert_eq!(
            toggled("a word", 2..6, Mark::Bold),
            ("a **word**".into(), "word".into())
        );
        assert_eq!(
            toggled("a word", 2..6, Mark::Italic),
            ("a _word_".into(), "word".into())
        );
        assert_eq!(
            toggled("a word", 2..6, Mark::Code),
            ("a `word`".into(), "word".into())
        );
    }

    #[test]
    fn the_marks_just_outside_the_selection_are_taken_off() {
        assert_eq!(
            toggled("a **word**", 4..8, Mark::Bold),
            ("a word".into(), "word".into())
        );
    }

    #[test]
    fn the_marks_inside_the_selection_are_taken_off() {
        assert_eq!(
            toggled("a **word**", 2..10, Mark::Bold),
            ("a word".into(), "word".into())
        );
    }

    #[test]
    fn another_mark_does_not_count_as_this_one() {
        assert_eq!(
            toggled("_word_", 1..5, Mark::Bold),
            ("_**word**_".into(), "word".into())
        );
        assert_eq!(toggled("**a**", 0..5, Mark::Italic).0, "_**a**_");
    }

    #[test]
    fn the_word_at_the_cursor_stands_in_for_no_selection() {
        assert_eq!(toggled("a word", 4..4, Mark::Bold).0, "a **word**");
        assert_eq!(toggled("a word", 6..6, Mark::Bold).0, "a **word**");
        assert_eq!(toggled("a **word**", 6..6, Mark::Bold).0, "a word");
    }

    #[test]
    fn no_word_writes_an_empty_pair_with_the_cursor_between() {
        let edit = toggle("a  b", 2..2, Mark::Code).expect("an edit");
        assert_eq!(apply("a  b", &edit), ("a `` b".into(), 3..3));
    }

    #[test]
    fn non_ascii_selections_are_wrapped_and_unwrapped() {
        let text = "på ærø";
        let start = text.find('æ').unwrap();
        let (wrapped, selected) = toggled(text, start..text.len(), Mark::Bold);
        assert_eq!(wrapped, "på **ærø**");
        assert_eq!(selected, "ærø");
        let at = wrapped.find('æ').unwrap();
        assert_eq!(toggled(&wrapped, at..at + "ærø".len(), Mark::Bold).0, text);
        assert_eq!(toggled("日本語 x", 6..6, Mark::Italic).0, "_日本語_ x");
    }

    #[test]
    fn a_selection_off_a_character_boundary_makes_no_edit() {
        assert_eq!(toggle("æ", 1..2, Mark::Bold), None);
        assert_eq!(toggle("a", 0..9, Mark::Bold), None);
    }

    #[test]
    fn a_pasted_address_over_a_selection_makes_a_link() {
        let edit = on_paste("a word", 2..6, "https://example.com").expect("an edit");
        assert_eq!(
            apply("a word", &edit),
            ("a [word](https://example.com)".into(), 29..29)
        );
        let edit = on_paste("æ ø", 0..2, " http://x.dk/a?b=1\n").expect("an edit");
        assert_eq!(apply("æ ø", &edit).0, "[æ](http://x.dk/a?b=1) ø");
    }

    #[test]
    fn any_other_paste_is_left_to_the_field() {
        assert_eq!(on_paste("a word", 2..2, "https://example.com"), None);
        assert_eq!(on_paste("a word", 2..6, "example.com"), None);
        assert_eq!(on_paste("a word", 2..6, "https://"), None);
        assert_eq!(on_paste("a word", 2..6, "https://a.com b"), None);
        assert_eq!(on_paste("a word", 2..6, "see https://a.com"), None);
        assert_eq!(on_paste("a\nb", 0..3, "https://a.com"), None);
        assert_eq!(on_paste("æ", 1..2, "https://a.com"), None);
    }
}
