//! The names in code: which one is meant, and what is asked about it.

use std::ops::Range;

use proofread_comparison::Side;

/// A name in a file on show: the file's displayed path, the one-based line and
/// the bytes of the line that are the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamePick {
    pub path: String,
    pub side: Side,
    pub line: usize,
    pub bytes: Range<usize>,
    pub name: String,
}

/// What the reviewer asks of a name, or of the card about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameAsk {
    Definition(NamePick),
    Uses(NamePick),
    /// Lets servers read this repository's code from now on.
    Allow,
    Retry,
    OpenSettings,
    /// One of several definitions, by its place in the card.
    Choose(usize),
    /// Goes to the definition the card shows.
    GoTo,
    CloseCard,
}

impl NameAsk {
    pub(crate) fn of(name: NamePick, uses: bool) -> Self {
        if uses {
            Self::Uses(name)
        } else {
            Self::Definition(name)
        }
    }
}

/// Longer than anyone names a thing: data in a string, or a minified line.
const LONGEST_NAME: usize = 256;

/// Never a name, except after a `.` or a `::` (`map.delete`, `Self::default`).
const KEYWORDS: [&str; 44] = [
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "def",
    "do",
    "dyn",
    "elif",
    "else",
    "except",
    "export",
    "extends",
    "extern",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "impl",
    "implements",
    "import",
    "in",
    "instanceof",
    "lambda",
    "let",
    "mut",
    "nonlocal",
    "null",
    "pub",
    "raise",
    "return",
    "static",
    "switch",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "while",
];

/// Keywords of one language that are ordinary names in another. They are one
/// where a space and then an operand follow: `type Id`, but `type(x)`.
const KEYWORDS_BEFORE_AN_OPERAND: [&str; 34] = [
    "and",
    "assert",
    "chan",
    "default",
    "defer",
    "del",
    "delete",
    "enum",
    "fn",
    "from",
    "func",
    "global",
    "go",
    "interface",
    "is",
    "loop",
    "match",
    "mod",
    "move",
    "new",
    "not",
    "of",
    "or",
    "package",
    "range",
    "ref",
    "select",
    "struct",
    "trait",
    "type",
    "unsafe",
    "use",
    "where",
    "with",
];

/// The name around this byte of a line, if one is there. The byte just after a
/// name still means that name.
pub fn name_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let word = word_around(text, at);
    if !word.is_empty() {
        // On the `r` of `r#type`.
        return name_of(text, word.clone()).or_else(|| raw_after(text, &word));
    }
    // On the `#` of `r#type`.
    let next = at + 1;
    (text[at..].starts_with('#') && text.is_char_boundary(next))
        .then(|| word_around(text, next))
        .filter(|word| is_raw(text, word.start))
        .and_then(|word| name_of(text, word))
}

/// Every name of a line, in order.
pub fn names_in(text: &str) -> Vec<Range<usize>> {
    let mut names = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(in_word) {
        let start = at + start;
        at = start + word_length(&text[start..]);
        names.extend(name_of(text, start..at));
    }
    names
}

/// Letters of any script, digits, and what the languages add to them.
fn in_word(character: char) -> bool {
    character.is_alphanumeric()
        || matches!(character, '_' | '$')
        // Accents written after their letter.
        || matches!(character, '\u{0300}'..='\u{036f}')
}

fn word_length(text: &str) -> usize {
    text.find(|character| !in_word(character))
        .unwrap_or(text.len())
}

/// Everything around this byte that could be of one name, which may be nothing.
fn word_around(text: &str, at: usize) -> Range<usize> {
    let before = { text[..at].chars().rev() }
        .take_while(|character| in_word(*character))
        .map(char::len_utf8)
        .sum::<usize>();
    at - before..at + word_length(&text[at..])
}

fn is_raw(text: &str, start: usize) -> bool {
    let Some(before) = text[..start].strip_suffix("r#") else {
        return false;
    };
    !before.ends_with(in_word)
}

fn raw_after(text: &str, prefix: &Range<usize>) -> Option<Range<usize>> {
    let start = prefix.end + 1;
    if &text[prefix.clone()] != "r" || !text[prefix.end..].starts_with('#') {
        return None;
    }
    name_of(text, start..start + word_length(&text[start..]))
}

/// The word, when it is a name.
fn name_of(text: &str, word: Range<usize>) -> Option<Range<usize>> {
    let (before, after) = (&text[..word.start], &text[word.end..]);
    let name = &text[word.clone()];
    let first = name.chars().next()?;
    // A number and its suffix are one word, which a digit begins.
    if !(first.is_alphabetic() || matches!(first, '_' | '$')) || name.len() > LONGEST_NAME {
        return None;
    }
    if is_raw(text, word.start) {
        return Some(word);
    }
    let is_prefix = || {
        let quoted = after.starts_with(['"', '\'']);
        let raw = matches!(name, "r" | "br" | "cr") && after.starts_with('#');
        raw || quoted
            && name.len() <= 2
            && name
                .chars()
                .all(|character| "bBcCfFrRuU".contains(character))
    };
    // A lifetime, a label or the start of a string.
    let is_quoted = before.ends_with('\'');
    // `_` alone stands for no name, and `${` begins a value in a template.
    let is_filler = name == "_" || name == "$" && after.starts_with('{');
    if is_quoted || is_filler || is_prefix() || is_keyword(before, name, after) {
        return None;
    }
    Some(word)
}

fn is_keyword(before: &str, name: &str, after: &str) -> bool {
    let is_member = before.ends_with("::") || before.ends_with('.') && !before.ends_with("..");
    if is_member {
        return name == "await";
    }
    KEYWORDS.contains(&name)
        || KEYWORDS_BEFORE_AN_OPERAND.contains(&name) && comes_before_an_operand(after)
}

fn comes_before_an_operand(after: &str) -> bool {
    let operand = after.trim_start();
    if operand.len() == after.len() {
        return false;
    }
    let mut characters = operand.chars();
    match characters.next() {
        Some('(' | '[' | '{' | '"' | '\'' | '`') => true,
        // A reference, or an operator between two names.
        Some('&' | '*') => characters
            .next()
            .is_some_and(|next| in_word(next) || next == '('),
        Some(character) => in_word(character),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<&str> {
        names_in(text).into_iter().map(|name| &text[name]).collect()
    }

    fn at(text: &str, offset: usize) -> Option<&str> {
        name_at(text, offset).map(|name| &text[name])
    }

    #[test]
    fn the_names_of_a_line_are_found_in_each_language() {
        for (line, expected) in [
            (
                "pub fn load<'a>(path: &'a Path) -> Option<Self> {",
                vec!["load", "path", "Path", "Option", "Self"],
            ),
            (
                "    let mut total = self.count + 0u32;",
                vec!["total", "self", "count"],
            ),
            (
                "use crate::names::{name_at};",
                vec!["crate", "names", "name_at"],
            ),
            ("    where T: Into<U>, {", vec!["T", "Into", "U"]),
            (
                "export const $el = await this.find(`${id}`);",
                vec!["$el", "this", "find", "id"],
            ),
            (
                "async def load(self, naïve_名前=None):",
                vec!["load", "self", "naïve_名前", "None"],
            ),
            (
                "func (s *Server) Run(ctx context.Context) error {",
                vec!["s", "Server", "Run", "ctx", "context", "Context", "error"],
            ),
        ] {
            assert_eq!(names(line), expected, "{line}");
        }
    }

    #[test]
    fn numbers_lifetimes_and_string_prefixes_are_not_names() {
        assert!(names("0u32 1_000 0xff 1e10 10n 3.14f32").is_empty());
        assert!(names("'static 'a: loop { b'x' r\"\" br#\"\"# _ }").is_empty());
        assert_eq!(names("x.0.len"), ["x", "len"]);
    }

    #[test]
    fn a_raw_identifier_is_named_without_its_prefix() {
        let line = "self.r#type = r#fn();";
        assert_eq!(names(line), ["self", "type", "fn"]);
        for offset in 5..=11 {
            assert_eq!(at(line, offset), Some("type"), "{offset}");
        }
    }

    #[test]
    fn a_keyword_of_one_language_may_be_a_name_in_another() {
        assert_eq!(names("type Id = u8;"), ["Id", "u8"]);
        assert_eq!(names("type(value)"), ["type", "value"]);
        assert_eq!(names("match &found {"), ["found"]);
        assert_eq!(
            names("match = re.match(line)"),
            ["match", "re", "match", "line"]
        );
        assert_eq!(names("range && ref"), ["range", "ref"]);
        assert_eq!(names("items.delete(Self::default())")[1], "delete");
        assert_eq!(names("Self::default()"), ["Self", "default"]);
        assert_eq!(names("load().await?"), ["load"]);
    }

    #[test]
    fn the_byte_after_a_name_still_means_it() {
        let line = "a.née (b)";
        assert_eq!(at(line, 0), Some("a"));
        assert_eq!(at(line, 1), Some("a"));
        assert_eq!(
            [2, 4, 5, 6].map(|offset| at(line, offset)),
            [Some("née"); 4]
        );
        assert_eq!(at(line, 7), None);
        assert_eq!(at(line, 9), Some("b"));
        assert_eq!(at(line, 10), None);
        assert_eq!(at(line, 99), None);
        assert_eq!(at("", 0), None);
        assert_eq!(at("let x", 1), None);
    }

    #[test]
    fn what_is_found_at_a_byte_is_what_the_line_lists() {
        for line in [
            "fn r#type(x: &'a str) -> r#\"no\"# { x.len() + 1u8 }",
            "é名$_ r# r ## r#",
        ] {
            let listed = names_in(line);
            for offset in 0..=line.len() {
                if let Some(found) = name_at(line, offset) {
                    assert!(listed.contains(&found), "{offset}: {found:?}");
                }
            }
            for name in listed {
                assert_eq!(name_at(line, name.start), Some(name.clone()));
                assert_eq!(name_at(line, name.end), Some(name));
            }
        }
    }

    #[test]
    fn a_word_too_long_to_be_a_name_is_passed_over() {
        let line = format!("{} b", "a".repeat(LONGEST_NAME + 1));
        assert_eq!(names(&line), ["b"]);
    }
}
