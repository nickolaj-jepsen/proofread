//! Which parts of a Rust file are only there to test the rest. It reads the
//! tokens and no more, so what a macro makes is taken as it is written.

use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Word(&'a str),
    Sign(u8),
    Literal,
}

/// In bytes, from the first attribute of each item to its end.
pub(crate) fn test_parts(text: &str) -> Vec<Range<usize>> {
    let tokens = tokens(text);
    let mut parts = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        if sign(&tokens, at) != Some(b'#') {
            at += 1;
            continue;
        }
        let start = at;
        let mut is_test = false;
        let mut is_inner = false;
        while sign(&tokens, at) == Some(b'#') {
            is_inner = sign(&tokens, at + 1) == Some(b'!');
            let open = at + 1 + usize::from(is_inner);
            if sign(&tokens, open) != Some(b'[') {
                break;
            }
            let end = closing(&tokens, open);
            let is_of_test = is_test_attribute(&tokens[open + 1..end.min(tokens.len())]);
            at = end + 1;
            if is_inner {
                if is_of_test && start == 0 {
                    parts.push(0..text.len());
                    return parts;
                }
                break;
            }
            is_test |= is_of_test;
        }
        if at == start {
            at += 1;
        } else if is_test && !is_inner {
            at = item_end(&tokens, at);
            let end = at
                .checked_sub(1)
                .and_then(|last| tokens.get(last))
                .map_or(text.len(), |(_, place)| place.end);
            parts.push(tokens[start].1.start..end);
        }
    }
    parts
}

type Placed<'a> = (Token<'a>, Range<usize>);

fn sign(tokens: &[Placed<'_>], at: usize) -> Option<u8> {
    match tokens.get(at)?.0 {
        Token::Sign(sign) => Some(sign),
        _ => None,
    }
}

/// Where the bracket at `open` closes, or the end of all.
fn closing(tokens: &[Placed<'_>], open: usize) -> usize {
    let mut depth = 0_usize;
    for at in open..tokens.len() {
        match sign(tokens, at) {
            Some(b'(' | b'[' | b'{') => depth += 1,
            Some(b')' | b']' | b'}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// The token after the item that begins at `at`.
fn item_end(tokens: &[Placed<'_>], mut at: usize) -> usize {
    const ITEMS: [&str; 17] = [
        "pub",
        "fn",
        "mod",
        "impl",
        "struct",
        "enum",
        "trait",
        "union",
        "type",
        "const",
        "static",
        "use",
        "extern",
        "async",
        "unsafe",
        "macro_rules",
        "let",
    ];
    // A field, a variant or an arm ends at a comma, where an item goes on.
    let is_item = matches!(tokens.get(at), Some((Token::Word(word), _)) if ITEMS.contains(word));
    while at < tokens.len() {
        match sign(tokens, at) {
            Some(b';') => return at + 1,
            Some(b',') if !is_item => return at + 1,
            Some(b')' | b']' | b'}') => return at,
            Some(b'{') => {
                let end = closing(tokens, at) + 1;
                // `use a::{b, c};`
                return end + usize::from(sign(tokens, end) == Some(b';'));
            }
            Some(b'(' | b'[') => at = closing(tokens, at) + 1,
            _ => at += 1,
        }
    }
    tokens.len()
}

/// `test`, `tokio::test(…)`, `cfg(test)`, but not `cfg(not(test))`.
fn is_test_attribute(tokens: &[Placed<'_>]) -> bool {
    let arguments = tokens
        .iter()
        .position(|(token, _)| matches!(token, Token::Sign(b'(' | b'=')))
        .unwrap_or(tokens.len());
    let Some((Token::Word(name), _)) = tokens[..arguments].last() else {
        return false;
    };
    match *name {
        "test" | "bench" | "rstest" | "wasm_bindgen_test" => sign(tokens, arguments) != Some(b'='),
        "cfg" if arguments == 1 => needs_test(inside(&tokens[arguments..])),
        _ => false,
    }
}

/// The tokens between the first bracket and the one that closes it.
fn inside<'a, 't>(tokens: &'a [Placed<'t>]) -> &'a [Placed<'t>] {
    tokens
        .get(1..closing(tokens, 0).min(tokens.len()))
        .unwrap_or_default()
}

/// Whether the condition of a `cfg` only holds in a test.
fn needs_test(condition: &[Placed<'_>]) -> bool {
    match condition.first() {
        Some((Token::Word("test"), _)) => condition.len() == 1,
        Some((Token::Word("all"), _)) => conditions(&condition[1..]).any(needs_test),
        Some((Token::Word("any"), _)) => {
            let mut conditions = conditions(&condition[1..]).peekable();
            conditions.peek().is_some() && conditions.all(needs_test)
        }
        _ => false,
    }
}

fn conditions<'a, 't>(tokens: &'a [Placed<'t>]) -> impl Iterator<Item = &'a [Placed<'t>]> {
    let mut depth = 0_i32;
    inside(tokens)
        .split(move |(token, _)| {
            match token {
                Token::Sign(b'(') => depth += 1,
                Token::Sign(b')') => depth -= 1,
                _ => {}
            }
            depth == 0 && *token == Token::Sign(b',')
        })
        .filter(|condition| !condition.is_empty())
}

fn tokens(text: &str) -> Vec<Placed<'_>> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let start = at;
        let rest = &bytes[at..];
        let token = match byte {
            _ if byte.is_ascii_whitespace() => {
                at += 1;
                continue;
            }
            b'/' if rest.starts_with(b"//") => {
                at += line_length(rest);
                continue;
            }
            b'/' if rest.starts_with(b"/*") => {
                at += comment_length(rest);
                continue;
            }
            b'"' => {
                at += string_length(rest);
                Token::Literal
            }
            b'\'' => {
                at += quote_length(&text[at..]);
                Token::Literal
            }
            _ if byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii() => {
                at += rest
                    .iter()
                    .position(|it| !(it.is_ascii_alphanumeric() || *it == b'_' || !it.is_ascii()))
                    .unwrap_or(rest.len());
                let word = &text[start..at];
                match raw_length(word, &bytes[at..]) {
                    Some(length) => {
                        at += length;
                        Token::Literal
                    }
                    None => Token::Word(word),
                }
            }
            _ => {
                at += 1;
                Token::Sign(byte)
            }
        };
        tokens.push((token, start..at));
    }
    tokens
}

fn line_length(rest: &[u8]) -> usize {
    let end = rest.iter().position(|byte| *byte == b'\n');
    end.unwrap_or(rest.len())
}

fn comment_length(rest: &[u8]) -> usize {
    let mut depth = 0_usize;
    let mut at = 0;
    while at < rest.len() {
        if rest[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if rest[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    rest.len()
}

fn string_length(rest: &[u8]) -> usize {
    let mut at = 1;
    while let Some(byte) = rest.get(at) {
        at += match byte {
            b'"' => return at + 1,
            b'\\' => 2,
            _ => 1,
        };
    }
    rest.len()
}

/// A character, or the quote of a lifetime alone.
fn quote_length(rest: &str) -> usize {
    let mut after = rest.char_indices().skip(1);
    match after.next() {
        Some((_, '\\')) => {
            after.next();
            let end = after.find(|(_, character)| *character == '\'');
            end.map_or(rest.len(), |(at, _)| at + 1)
        }
        Some(_) => match after.next() {
            Some((at, '\'')) => at + 1,
            _ => 1,
        },
        None => 1,
    }
}

/// How much of a raw string follows its `r`, if that is what `word` begins.
fn raw_length(word: &str, rest: &[u8]) -> Option<usize> {
    if !matches!(word, "r" | "br" | "cr") {
        return None;
    }
    let hashes = rest.iter().take_while(|byte| **byte == b'#').count();
    if rest.get(hashes) != Some(&b'"') {
        return None;
    }
    let content = &rest[hashes + 1..];
    let end = (0..content.len()).find(|at| {
        content[*at] == b'"'
            && content[at + 1..].len() >= hashes
            && content[at + 1..][..hashes].iter().all(|it| *it == b'#')
    });
    Some(end.map_or(rest.len(), |end| hashes + 1 + end + 1 + hashes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str) -> Vec<&str> {
        test_parts(text).into_iter().map(|it| &text[it]).collect()
    }

    #[test]
    fn a_test_is_known_with_its_other_attributes() {
        let text = "fn a() { b(); }\n#[ignore]\n#[test]\nfn t<A, B>() -> u8 where A: C, B: D { a() }\nfn c() {}";
        let found = parts(text);
        assert_eq!(found.len(), 1);
        assert!(found[0].starts_with("#[ignore]") && found[0].ends_with("{ a() }"));
    }

    #[test]
    fn conditions_count_only_when_they_need_a_test() {
        for (attribute, is_test) in [
            ("cfg(test)", true),
            ("cfg(all(unix, test))", true),
            ("cfg(any(test, all(test, unix)))", true),
            ("cfg(any(test, feature = \"x\"))", false),
            ("cfg(not(test))", false),
            ("cfg(all(unix, not(test)))", false),
            ("cfg(feature = \"test\")", false),
            ("cfg_attr(test, derive(Debug))", false),
            ("cfg(any())", false),
            ("tokio::test(flavor = \"x\")", true),
            ("gpui::test", true),
            ("doc = \"test\"", false),
            ("allow(test)", false),
        ] {
            let text = format!("#[{attribute}]\nmod m {{}}");
            assert_eq!(!parts(&text).is_empty(), is_test, "{attribute}");
        }
    }

    #[test]
    fn brackets_in_strings_characters_and_comments_are_not_counted() {
        let text = r####"#[cfg(test)]
mod tests {
    // }
    /* } /* } */ } */
    const A: &str = "}\"}";
    const B: &str = r##"}"#}"##;
    const C: char = '}';
    const D: char = '\'';
    const E: &[u8] = br"}";
    fn f<'a>(r#type: &'a str) {}
}
fn after() {}"####;
        let found = parts(text);
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("(r#type: &'a str) {}\n}"));
    }

    #[test]
    fn what_a_condition_is_on_ends_where_it_does() {
        assert_eq!(parts("#[cfg(test)] use a::{b, c}; use d;").len(), 1);
        assert_eq!(
            parts("#[cfg(test)] use a::{b, c}; use d;"),
            ["#[cfg(test)] use a::{b, c};"]
        );
        assert_eq!(
            parts("struct A { #[cfg(test)] b: u8, c: u8 }"),
            ["#[cfg(test)] b: u8,"]
        );
        assert_eq!(
            parts("struct A { #[cfg(test)] b: u8 } fn c() {}"),
            ["#[cfg(test)] b: u8 "].map(str::trim_end)
        );
        assert_eq!(
            parts("#[cfg(test)] const A: [u8; 3] = [1, 2, 3]; const B: u8 = 1;"),
            ["#[cfg(test)] const A: [u8; 3] = [1, 2, 3];"]
        );
    }

    #[test]
    fn a_whole_file_can_be_for_tests() {
        let text = "//! Doc\n#![cfg(test)]\nfn a() {}";
        assert_eq!(parts(text), [text]);
        assert!(test_parts("#![allow(dead_code)]\nfn a() {}").is_empty());
    }

    #[test]
    fn text_that_breaks_off_is_read_to_its_end() {
        for text in [
            "#[test",
            "#",
            "#[test]",
            "#[cfg(",
            "#[cfg(test)] mod a {",
            "r#\"",
            "'",
            "'\\",
            "\"\\",
            "/*",
            "#[test] fn a() { 'é",
            "#![",
            "b'",
            "#[]",
            "}}}#[test])",
        ] {
            test_parts(text);
        }
    }
}
