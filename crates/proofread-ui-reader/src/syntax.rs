//! Syntax colours for the diff, parsed over each side's whole file.
//!
//! The diff component parses every hunk on its own, so a hunk that opens
//! inside a multi-line string or comment is coloured inside out. Proofread
//! holds both sides of a text file, so it parses a side once and gives each
//! hunk its slice of that; a hunk with no whole side to sit in is parsed alone.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, LazyLock, OnceLock, RwLock},
};

use gpui_kit::HighlightStyle;
use gpui_kit::component::highlighter::HighlightTheme;
use proofread_comparison::{ChangedFile, Content, FileSide};
use syntect::{
    parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet},
    util::LinesWithEndings,
};

/// The syntaxes the diff component's own highlighter uses.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// A larger side is not parsed whole; its hunks are parsed alone, as the diff
/// component would.
const WHOLE_SIDE_MAX_BYTES: usize = 2 * 1024 * 1024;

type Names = Vec<(Range<usize>, &'static str)>;

/// One side of one file, parsed the first time a hunk asks for it.
struct WholeSide {
    text: Arc<str>,
    names: OnceLock<Names>,
}

#[derive(Clone)]
struct Placement {
    side: Arc<WholeSide>,
    offset: usize,
}

/// Where each hunk sits in its whole side, keyed by the hunk's text without
/// its final line feed: the diff component hands the highlighter a hunk's
/// lines, and nothing else to tell which file they came from.
#[derive(Clone, Default)]
pub(crate) struct Placements(HashMap<Box<str>, Placement>);

impl Placements {
    pub(crate) fn of_file(&mut self, file: &ChangedFile, patch: &str) {
        let hunks = hunk_lines(patch);
        for (side, on_original) in [(file.original(), true), (file.modified(), false)] {
            let lines = hunks.iter().map(|(original, modified)| {
                if on_original {
                    original.clone()
                } else {
                    modified.clone()
                }
            });
            let Some(text) = whole_text(side) else {
                continue;
            };
            let starts = line_starts(&text);
            let side = Arc::new(WholeSide {
                text,
                names: OnceLock::new(),
            });
            for lines in lines.filter(|lines| !lines.is_empty()) {
                let (Some(&start), Some(&end)) =
                    (starts.get(lines.start - 1), starts.get(lines.end - 1))
                else {
                    continue;
                };
                let hunk = &side.text[start..end];
                let hunk = hunk.strip_suffix('\n').unwrap_or(hunk);
                self.0.insert(
                    hunk.into(),
                    Placement {
                        side: side.clone(),
                        offset: start,
                    },
                );
            }
        }
    }
}

fn whole_text(side: &FileSide) -> Option<Arc<str>> {
    match side.version()?.content() {
        Content::Text(text) if text.len() <= WHOLE_SIDE_MAX_BYTES => Some(text.clone()),
        _ => None,
    }
}

/// Byte offsets where each line starts, then the end of the text, so line `n`
/// (one-based) spans `starts[n - 1]..starts[n]`.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    if starts.last() != Some(&text.len()) {
        starts.push(text.len());
    }
    starts
}

/// Each hunk's one-based line range on the original and the modified side,
/// read from its header.
fn hunk_lines(patch: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let run = |range: &str| -> Option<Range<usize>> {
        let (start, count) = match range.split_once(',') {
            Some((start, count)) => (start.parse::<usize>().ok()?, count.parse().ok()?),
            None => (range.parse().ok()?, 1),
        };
        Some(if count == 0 {
            0..0
        } else {
            start..start + count
        })
    };
    patch
        .lines()
        .filter_map(|line| {
            let ranges = line.strip_prefix("@@ -")?.split(" @@").next()?;
            let (original, modified) = ranges.split_once(" +")?;
            Some((run(original)?, run(modified)?))
        })
        .collect()
}

/// What the reader's diff highlights with. The reader replaces the placements
/// before it shows the files they were made for.
#[derive(Clone, Default)]
pub(crate) struct WholeFileSyntax(Arc<RwLock<Placements>>);

impl WholeFileSyntax {
    pub(crate) fn replace(&self, placements: Placements) {
        *self
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = placements;
    }

    pub(crate) fn extend(&self, placements: Placements) {
        self.0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0
            .extend(placements.0);
    }

    /// Styles are resolved now, so the diff needs a new highlighter when the
    /// theme changes.
    pub(crate) fn highlighter(
        &self,
        theme: Arc<HighlightTheme>,
    ) -> impl Fn(&str, &str) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync + 'static {
        let syntax = self.clone();
        move |language, text| {
            syntax
                .names(language, text)
                .into_iter()
                .filter_map(|(range, name)| Some((range, theme.style(name)?)))
                .collect()
        }
    }

    fn names(&self, language: &str, text: &str) -> Names {
        let Some(syntax) = find_syntax(language) else {
            return Names::new();
        };
        let key = text.strip_suffix('\n').unwrap_or(text);
        let placement = self
            .0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0
            .get(key)
            .cloned();
        let Some(Placement { side, offset }) = placement else {
            return parse(syntax, text);
        };
        let names = side.names.get_or_init(|| parse(syntax, &side.text));
        let end = offset + key.len();
        let first = names.partition_point(|(range, _)| range.end <= offset);
        names[first..]
            .iter()
            .take_while(|(range, _)| range.start < end)
            .map(|(range, name)| {
                (
                    range.start.max(offset) - offset..range.end.min(end) - offset,
                    *name,
                )
            })
            .collect()
    }
}

/// The syntax for a language name as the diff component spells it.
fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    let alias = match language {
        "text" => return None,
        "csharp" => "cs",
        "make" => "Makefile",
        "markdown_inline" => "md",
        "embedded_template" | "ejs" => "erb",
        other => other,
    };
    [language, alias]
        .into_iter()
        .find_map(|token| SYNTAXES.find_syntax_by_token(token))
        .filter(|syntax| syntax.name != "Plain Text")
}

/// The spans of `text` that name a theme colour, in order and not overlapping.
fn parse(syntax: &SyntaxReference, text: &str) -> Names {
    let mut parser = ParseState::new(syntax);
    let mut scopes = ScopeStack::new();
    let mut known = HashMap::<Scope, Option<&'static str>>::new();
    let mut names = Names::new();
    let mut offset = 0;
    let mut push = |range: Range<usize>, scopes: &ScopeStack, names: &mut Names| {
        if range.is_empty() {
            return;
        }
        let name = scopes
            .scopes
            .iter()
            .rev()
            .find_map(|scope| *known.entry(*scope).or_insert_with(|| semantic_name(*scope)));
        if let Some(name) = name {
            match names.last_mut() {
                Some((last, last_name)) if last.end == range.start && *last_name == name => {
                    last.end = range.end;
                }
                _ => names.push((range, name)),
            }
        }
    };
    for line in LinesWithEndings::from(text) {
        // A line syntect cannot parse keeps the scopes it started with.
        if let Ok(operations) = parser.parse_line(line, &SYNTAXES) {
            let mut cursor = 0;
            for (index, operation) in operations {
                push(offset + cursor..offset + index, &scopes, &mut names);
                let _ = scopes.apply(&operation);
                cursor = index;
            }
            push(offset + cursor..offset + line.len(), &scopes, &mut names);
        }
        offset += line.len();
    }
    names
}

/// The theme's name for a TextMate scope, or `None` to let an enclosing scope
/// decide. The same mapping as the diff component's own highlighter, so the
/// colours do not change with who parsed them.
fn semantic_name(scope: Scope) -> Option<&'static str> {
    let scope = scope.build_string();
    let is = |prefix: &str| {
        scope == prefix
            || scope
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    let name = if is("punctuation.definition.string")
        || is("punctuation.definition.comment")
        || is("invalid")
        || is("meta")
        || is("source")
        || is("text")
    {
        return None;
    } else if is("comment.block.documentation") || is("comment.line.documentation") {
        "comment.doc"
    } else if is("comment") {
        "comment"
    } else if is("constant.character.escape") {
        "string.escape"
    } else if is("string.regexp") {
        "string.regex"
    } else if is("string") {
        "string"
    } else if is("constant.numeric") {
        "number"
    } else if is("constant.language.boolean") {
        "boolean"
    } else if is("constant") || is("support.constant") || is("entity.name.constant") {
        "constant"
    } else if is("keyword.operator") {
        "operator"
    } else if is("keyword.control.import") || is("meta.preprocessor") {
        "preproc"
    } else if is("keyword") || is("storage.modifier") {
        "keyword"
    } else if is("storage.type") {
        // `fn`, `class` and `let` are declarations, `int` and `bool` are types.
        if [
            "class",
            "enum",
            "function",
            "impl",
            "interface",
            "module",
            "namespace",
            "struct",
            "trait",
            "type",
            "let",
            "var",
            "const",
        ]
        .iter()
        .any(|word| scope.contains(word))
        {
            "keyword"
        } else {
            "type"
        }
    } else if is("entity.name.function")
        || is("support.function")
        || is("variable.function")
        || is("meta.function-call")
    {
        "function"
    } else if is("entity.name.type")
        || is("entity.name.class")
        || is("entity.name.struct")
        || is("entity.name.enum")
        || is("entity.name.trait")
        || is("entity.name.interface")
        || is("entity.other.inherited-class")
        || is("support.type")
        || is("support.class")
    {
        "type"
    } else if is("entity.name.tag") {
        "tag"
    } else if is("entity.other.attribute-name") {
        "attribute"
    } else if is("entity.name.label") {
        "label"
    } else if is("entity.name.section") || is("markup.heading") {
        "title"
    } else if is("variable.language") {
        "variable.special"
    } else if is("variable.other.member")
        || is("variable.other.property")
        || is("support.variable.property")
        || is("meta.mapping.key")
    {
        "property"
    } else if is("variable") {
        "variable"
    } else if is("markup.bold") {
        "emphasis.strong"
    } else if is("markup.italic") {
        "emphasis"
    } else if is("markup.underline.link") {
        "link_uri"
    } else if is("markup.raw") {
        "text.literal"
    } else if is("markup.list") {
        "punctuation.list_marker"
    } else if is("punctuation.section") || is("punctuation.definition.block") {
        "punctuation.bracket"
    } else if is("punctuation.separator") || is("punctuation.terminator") {
        "punctuation.delimiter"
    } else if is("punctuation") {
        "punctuation"
    } else {
        return None;
    };
    Some(name)
}

#[cfg(test)]
mod tests {
    use proofread_comparison::FileId;

    use super::*;

    /// A string that opens before the hunk and closes on its first line.
    const SOURCE: &str =
        "fn main() {\n    let message = \"one\n\n\n\ntwo\";\n    let total = 1;\n}\n";

    const PATCH: &str = "diff --git a/m.rs b/m.rs\n--- a/m.rs\n+++ b/m.rs\n\
                         @@ -6,2 +6,3 @@\n two\";\n     let total = 1;\n+    let more = 2;\n";

    fn syntax_for(original: &str, modified: &str) -> WholeFileSyntax {
        let file = ChangedFile::new(
            FileId::new("m.rs"),
            FileSide::present("m.rs", Content::text(original)),
            FileSide::present("m.rs", Content::text(modified)),
        );
        let mut placements = Placements::default();
        placements.of_file(&file, PATCH);
        let syntax = WholeFileSyntax::default();
        syntax.replace(placements);
        syntax
    }

    fn named<'a>(text: &'a str, names: &Names, name: &str) -> Vec<&'a str> {
        names
            .iter()
            .filter(|(_, named)| *named == name)
            .map(|(range, _)| &text[range.clone()])
            .collect()
    }

    #[test]
    fn a_hunk_that_opens_inside_a_string_is_coloured_from_the_whole_file() {
        let modified = SOURCE.replace("total = 1;\n", "total = 1;\n    let more = 2;\n");
        let syntax = syntax_for(SOURCE, &modified);
        let hunk = "two\";\n    let total = 1;\n    let more = 2;\n";

        let names = syntax.names("rust", hunk);

        assert_eq!(named(hunk, &names, "string"), vec!["two\""]);
        assert_eq!(named(hunk, &names, "keyword"), vec!["let", "let"]);
    }

    #[test]
    fn a_hunk_with_no_whole_file_is_parsed_alone() {
        let syntax = WholeFileSyntax::default();
        let hunk = "two\";\n    let total = 1;\n";

        let names = syntax.names("rust", hunk);

        assert_eq!(
            named(hunk, &names, "string"),
            vec!["\";\n    let total = 1;\n"]
        );
    }

    #[test]
    fn hunk_headers_give_each_side_its_lines() {
        assert_eq!(
            hunk_lines("@@ -6,2 +6,3 @@ fn\n x\n@@ -9 +10,0 @@\n-y\n"),
            vec![(6..8, 6..9), (9..10, 0..0)]
        );
    }

    #[test]
    fn a_last_line_with_no_line_feed_still_places_its_hunk() {
        let original = "let a = 1;\nlet b = 2;";
        let modified = "let a = 1;\nlet b = 3;";
        let file = ChangedFile::new(
            FileId::new("m.rs"),
            FileSide::present("m.rs", Content::text(original)),
            FileSide::present("m.rs", Content::text(modified)),
        );
        let mut placements = Placements::default();
        placements.of_file(
            &file,
            "@@ -1,2 +1,2 @@\n let a = 1;\n-let b = 2;\n+let b = 3;\n",
        );

        assert!(placements.0.contains_key("let a = 1;\nlet b = 3;"));
        assert!(placements.0.contains_key("let a = 1;\nlet b = 2;"));
    }
}
