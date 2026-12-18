use markdown::mdast::Node;

/// The first `limit` characters of what `text` says, on one line and without
/// its Markdown marks: what a reader would read aloud. Code keeps its words, an
/// image is its description, and HTML is left out.
pub fn excerpt(text: &str, limit: usize) -> String {
    let mut words = String::new();
    let parsed = (!crate::too_costly(text))
        .then(|| markdown::to_mdast(text, &markdown::ParseOptions::gfm()).ok())
        .flatten();
    match parsed {
        Some(tree) => {
            // Depth first, with what separates one block from the next.
            let mut nodes = vec![&tree];
            while let Some(node) = nodes.pop() {
                match node {
                    Node::Text(text) => words.push_str(&text.value),
                    Node::InlineCode(code) => words.push_str(&code.value),
                    Node::Code(code) if code.lang.as_deref() == Some(SUGGESTION) => {
                        words.push_str(" Suggested change ");
                    }
                    Node::Code(code) => {
                        words.push(' ');
                        words.push_str(&code.value);
                        words.push(' ');
                    }
                    Node::Image(image) => words.push_str(&image.alt),
                    Node::Break(_) | Node::ThematicBreak(_) => words.push(' '),
                    Node::Paragraph(_)
                    | Node::Heading(_)
                    | Node::ListItem(_)
                    | Node::TableRow(_)
                    | Node::TableCell(_) => words.push(' '),
                    _ => {}
                }
                if let Some(children) = node.children() {
                    nodes.extend(children.iter().rev());
                }
            }
        }
        None => words.push_str(text),
    }
    let flat = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let head: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

const SUGGESTION: &str = "suggestion";

/// A stretch of a comment: words, or lines suggested in place of the ones the
/// comment is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part<'a> {
    Words(&'a str),
    Suggestion(Vec<&'a str>),
}

/// `text` split at its suggestion blocks: code fenced by three or more
/// backticks or tildes and marked `suggestion`. A block that is never closed is
/// words.
pub fn parts(text: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let mut words_from = 0;
    let mut at = 0;
    // The fence that is open: its mark, its length, where it began and, for a
    // suggestion, the lines so far.
    let mut open: Option<(char, usize, usize, Option<Vec<&str>>)> = None;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let plain = line.trim_end_matches(['\n', '\r']);
        match &mut open {
            None => {
                if let Some((mark, length)) = fence(plain) {
                    let info = plain.trim_start().trim_start_matches(mark).trim();
                    let lines = (info == SUGGESTION).then(Vec::new);
                    open = Some((mark, length, start, lines));
                }
            }
            Some((mark, length, began, lines)) => {
                let closes = fence(plain).is_some_and(|(found, run)| {
                    found == *mark
                        && run >= *length
                        && plain
                            .trim_start()
                            .trim_start_matches(found)
                            .trim()
                            .is_empty()
                });
                if closes {
                    if let Some(lines) = lines.take() {
                        if !text[words_from..*began].trim().is_empty() {
                            parts.push(Part::Words(&text[words_from..*began]));
                        }
                        parts.push(Part::Suggestion(lines));
                        words_from = at;
                    }
                    open = None;
                } else if let Some(lines) = lines {
                    lines.push(plain);
                }
            }
        }
    }
    if !text[words_from..].trim().is_empty() || parts.is_empty() {
        parts.push(Part::Words(&text[words_from..]));
    }
    parts
}

/// The mark and the length of the code fence `line` opens or closes.
pub fn fence(line: &str) -> Option<(char, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let mark = rest
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let run = rest.chars().take_while(|c| *c == mark).count();
    // Backticks after the run make the line inline code, not a fence.
    let inline = mark == '`' && rest[run..].contains('`');
    (run >= 3 && !inline).then_some((mark, run))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_excerpt_is_the_words_on_one_line_without_their_marks() {
        for (text, said) in [
            (
                "**Agreed**, the `header` should.",
                "Agreed, the header should.",
            ),
            ("# Title\n\nFirst\nsecond", "Title First second"),
            ("- one\n- two\n\n> quoted", "one two quoted"),
            ("see [the docs](https://example.com/x)", "see the docs"),
            (
                "![a chart](https://example.com/x.png) shows",
                "a chart shows",
            ),
            ("<b>loud</b> words", "loud words"),
            ("Try:\n```rust\nlet a = 1;\n```", "Try: let a = 1;"),
            (
                "```suggestion\nlet a = 1;\n```\nor so",
                "Suggested change or so",
            ),
            ("snake_case_name stays", "snake_case_name stays"),
        ] {
            assert_eq!(excerpt(text, 200), said, "{text:?}");
        }
        assert_eq!(excerpt("one two three", 7), "one two…");
        assert_eq!(excerpt("**one** two", 7), "one two");
        let deep = "> ".repeat(2_000) + "deep";
        assert!(excerpt(&deep, 10).ends_with('…'), "shown as written");
    }

    #[test]
    fn a_comment_is_split_at_its_suggestions() {
        assert_eq!(
            parts("Could be:\n```suggestion\nlet b = 2;\n  let c;\n```\nRight?"),
            [
                Part::Words("Could be:\n"),
                Part::Suggestion(vec!["let b = 2;", "  let c;"]),
                Part::Words("Right?"),
            ]
        );
        assert_eq!(
            parts("```suggestion\r\n```"),
            [Part::Suggestion(Vec::new())],
            "nothing in place of the lines: they go"
        );
        for whole in [
            "just words",
            "",
            "```rust\nlet a;\n```",
            "```suggestion\nnever closed",
            "````\n```suggestion\nquoted\n```\n````",
            "    ```suggestion\n    x\n    ```",
        ] {
            assert_eq!(parts(whole), [Part::Words(whole)], "{whole:?}");
        }
    }

    #[test]
    fn a_line_of_inline_code_in_three_backticks_hides_no_suggestion() {
        assert_eq!(
            parts("```foo()``` is slow here:\n```suggestion\nbar()\n```"),
            [
                Part::Words("```foo()``` is slow here:\n"),
                Part::Suggestion(vec!["bar()"]),
            ]
        );
    }
}
