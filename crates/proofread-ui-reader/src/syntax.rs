//! Syntax colours and changed-word marks for the diff, made by Proofread.
//!
//! The diff component parses every hunk on its own, so a hunk that opens
//! inside a multi-line string or comment is coloured inside out. Proofread
//! holds both sides of a text file, so it parses a side once and gives each
//! hunk its slice of that; a hunk with no whole side to sit in is parsed alone.
//!
//! The component's own changed-word marks compare whitespace too, so the reader
//! turns them off and marks words here instead (see `changed_words`), painted
//! as the component paints its own.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, LazyLock, OnceLock, RwLock},
};

use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::{HighlightStyle, Hsla};
use proofread_comparison::{ChangedFile, Content, FileSide, Side};
use syntect::{
    parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet},
    util::LinesWithEndings,
};

use crate::changed_words::{changed_words, edited_lines};

/// The syntaxes the diff component's own highlighter uses.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// A larger side is not parsed whole; its hunks are parsed alone, as the diff
/// component would.
const WHOLE_SIDE_MAX_BYTES: usize = 2 * 1024 * 1024;

/// The language a file with no known syntax is given, so the diff component
/// still asks the highlighter for its changed-word marks (it skips "text").
pub(crate) const NO_SYNTAX: &str = "plain";

type Names = Vec<(Range<usize>, &'static str)>;

/// One side of one file, parsed the first time a hunk asks for it.
struct WholeSide {
    text: Arc<str>,
    names: OnceLock<Names>,
}

/// One side of one hunk.
#[derive(Clone)]
struct HunkSide {
    side: Side,
    /// The whole side, and where the hunk starts in it.
    whole: Option<(Arc<WholeSide>, usize)>,
    /// Changed words, as byte ranges in the hunk's text.
    marks: Arc<[Range<usize>]>,
}

/// Every hunk side of the files shown, keyed by its text without the final
/// line feed: the diff component hands the highlighter a hunk's lines, and
/// nothing else to tell which file they came from.
#[derive(Clone, Default)]
pub(crate) struct Placements {
    sides: HashMap<Box<str>, HunkSide>,
    /// Those of the files with whitespace hidden, where that differs. The
    /// modified side has the same text in both, and may have other marks.
    whitespace_hidden: HashMap<Box<str>, HunkSide>,
    hide_whitespace: bool,
}

impl Placements {
    pub(crate) fn of_file(&mut self, file: &ChangedFile, patch: &str) {
        place(&mut self.sides, file, patch);
    }

    pub(crate) fn of_file_with_whitespace_hidden(&mut self, file: &ChangedFile, patch: &str) {
        place(&mut self.whitespace_hidden, file, patch);
    }

    fn find(&self, key: &str) -> Option<&HunkSide> {
        self.hide_whitespace
            .then(|| self.whitespace_hidden.get(key))
            .flatten()
            .or_else(|| self.sides.get(key))
    }
}

fn place(sides: &mut HashMap<Box<str>, HunkSide>, file: &ChangedFile, patch: &str) {
    let wholes = [file.original(), file.modified()].map(|side| {
        whole_text(side).map(|text| {
            let starts = line_starts(&text);
            let side = Arc::new(WholeSide {
                text,
                names: OnceLock::new(),
            });
            (side, starts)
        })
    });
    for mut hunk in hunks(patch) {
        for (ix, side) in [Side::Original, Side::Modified].into_iter().enumerate() {
            let text = &hunk.text[ix];
            let key = text.strip_suffix('\n').unwrap_or(text);
            if key.is_empty() {
                continue;
            }
            let whole = wholes[ix].as_ref().and_then(|(whole, starts)| {
                let offset = *starts.get(hunk.start[ix].checked_sub(1)?)?;
                (whole.text.get(offset..offset + key.len()) == Some(key))
                    .then(|| (whole.clone(), offset))
            });
            sides.insert(
                key.into(),
                HunkSide {
                    side,
                    whole,
                    marks: std::mem::take(&mut hunk.marks[ix]).into(),
                },
            );
        }
    }
}

fn whole_text(side: &FileSide) -> Option<Arc<str>> {
    match side.version()?.content() {
        Content::Text(text) if text.len() <= WHOLE_SIDE_MAX_BYTES => Some(text.clone()),
        _ => None,
    }
}

/// Byte offsets where each line starts, so line `n` (one-based) starts at
/// `starts[n - 1]`.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    starts
}

/// One hunk as the diff component reads it: each side's lines, each ending in
/// a line feed, and the changed words of each removed line and the added line
/// paired with it.
#[derive(Default)]
struct Hunk {
    /// The one-based first line on each side.
    start: [usize; 2],
    text: [String; 2],
    marks: [Vec<Range<usize>>; 2],
    /// The run of removed and added lines not yet paired: where each starts in
    /// its side's text.
    removed: Vec<usize>,
    added: Vec<usize>,
}

impl Hunk {
    fn push(&mut self, ix: usize, content: &str) -> usize {
        let at = self.text[ix].len();
        self.text[ix].push_str(content);
        self.text[ix].push('\n');
        at
    }

    /// Marks the changed words of each removed line and the added line it was
    /// edited into. Side by side the diff component still draws the nth removed
    /// line beside the nth added one, so a pair is not always on one row.
    fn pair(&mut self) {
        let line = |text: &str, at: usize| {
            let rest = &text[at..];
            at..at + rest.find('\n').unwrap_or(rest.len())
        };
        let lines = |ix: usize, starts: &[usize]| -> Vec<Range<usize>> {
            starts.iter().map(|&at| line(&self.text[ix], at)).collect()
        };
        let (removed, added) = (lines(0, &self.removed), lines(1, &self.added));
        let texts = |ix: usize, lines: &[Range<usize>]| -> Vec<&str> {
            lines
                .iter()
                .map(|line| &self.text[ix][line.clone()])
                .collect()
        };
        let (old, new) = (texts(0, &removed), texts(1, &added));
        let shift = |at: usize| move |run: Range<usize>| run.start + at..run.end + at;
        let mut marks: [Vec<Range<usize>>; 2] = Default::default();
        for (old_ix, new_ix) in edited_lines(&old, &new) {
            let (old_runs, new_runs) = changed_words(old[old_ix], new[new_ix]);
            marks[0].extend(old_runs.into_iter().map(shift(removed[old_ix].start)));
            marks[1].extend(new_runs.into_iter().map(shift(added[new_ix].start)));
        }
        for (held, found) in self.marks.iter_mut().zip(marks) {
            held.extend(found);
        }
        self.removed.clear();
        self.added.clear();
    }
}

fn hunks(patch: &str) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let mut current: Option<Hunk> = None;
    for line in patch.split_inclusive('\n') {
        let line = line.strip_suffix('\n').unwrap_or(line);
        if let Some(start) = hunk_start(line) {
            hunks.extend(current.take().map(finished));
            current = Some(Hunk {
                start,
                ..Hunk::default()
            });
            continue;
        }
        let Some(hunk) = current.as_mut() else {
            continue;
        };
        match line.as_bytes().first() {
            Some(b' ') | None => {
                hunk.pair();
                let content = line.get(1..).unwrap_or("");
                hunk.push(0, content);
                hunk.push(1, content);
            }
            Some(b'-') => {
                let at = hunk.push(0, &line[1..]);
                hunk.removed.push(at);
            }
            Some(b'+') => {
                let at = hunk.push(1, &line[1..]);
                hunk.added.push(at);
            }
            Some(b'\\') => {}
            Some(_) => hunks.extend(current.take().map(finished)),
        }
    }
    hunks.extend(current.map(finished));
    hunks
}

fn finished(mut hunk: Hunk) -> Hunk {
    hunk.pair();
    hunk
}

/// The first line on each side, from a hunk header.
fn hunk_start(line: &str) -> Option<[usize; 2]> {
    let ranges = line.strip_prefix("@@ -")?.split(" @@").next()?;
    let (original, modified) = ranges.split_once(" +")?;
    let start = |range: &str| range.split(',').next()?.parse::<usize>().ok();
    Some([start(original)?, start(modified)?])
}

/// The colours the highlighter paints with, taken from the theme.
#[derive(Clone)]
pub(crate) struct Colours {
    pub syntax: Arc<HighlightTheme>,
    pub removed: Hsla,
    pub added: Hsla,
}

impl Colours {
    pub(crate) fn of(theme: &gpui_kit::component::Theme) -> Self {
        Self {
            syntax: theme.highlight_theme.clone(),
            removed: theme.danger,
            added: theme.success,
        }
    }

    pub(crate) fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.syntax, &other.syntax)
            && self.removed == other.removed
            && self.added == other.added
    }
}

/// What the reader's diff highlights with. The reader replaces the placements
/// before it shows the files they were made for.
#[derive(Clone, Default)]
pub(crate) struct DiffHighlighter(Arc<RwLock<Placements>>);

impl DiffHighlighter {
    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Placements> {
        self.0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn replace(&self, placements: Placements) {
        let mut held = self.write();
        *held = Placements {
            hide_whitespace: held.hide_whitespace,
            ..placements
        };
    }

    pub(crate) fn hide_whitespace(&self, hide: bool) {
        self.write().hide_whitespace = hide;
    }

    pub(crate) fn extend(&self, placements: Placements) {
        let mut held = self.write();
        held.sides.extend(placements.sides);
        held.whitespace_hidden.extend(placements.whitespace_hidden);
    }

    /// Styles are resolved now, so the diff needs a new highlighter when the
    /// theme changes.
    pub(crate) fn highlighter(
        &self,
        colours: Colours,
    ) -> impl Fn(&str, &str) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync + 'static {
        let highlighter = self.clone();
        move |language, text| {
            let hunk = highlighter.hunk(text);
            let mut styles: Vec<_> = names(language, text, hunk.as_ref())
                .into_iter()
                .filter_map(|(range, name)| Some((range, colours.syntax.style(name)?)))
                .collect();
            // After the syntax, as the diff component orders its own marks.
            if let Some(hunk) = hunk {
                let colour = match hunk.side {
                    Side::Original => colours.removed,
                    Side::Modified => colours.added,
                };
                let mark = HighlightStyle {
                    background_color: Some(colour.opacity(0.3)),
                    ..HighlightStyle::default()
                };
                styles.extend(hunk.marks.iter().map(|range| (range.clone(), mark)));
            }
            styles
        }
    }

    fn hunk(&self, text: &str) -> Option<HunkSide> {
        let key = text.strip_suffix('\n').unwrap_or(text);
        self.0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .find(key)
            .cloned()
    }
}

/// Code outside a diff, in the colours it has in one.
pub fn code_styles(
    language: &str,
    text: &str,
    theme: &gpui_kit::component::Theme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    names(language, text, None)
        .into_iter()
        .filter_map(|(range, name)| Some((range, theme.highlight_theme.style(name)?)))
        .collect()
}

fn names(language: &str, text: &str, hunk: Option<&HunkSide>) -> Names {
    let Some(syntax) = find_syntax(language) else {
        return Names::new();
    };
    let Some((whole, offset)) = hunk.and_then(|hunk| hunk.whole.as_ref()) else {
        return parse(syntax, text);
    };
    let names = whole.names.get_or_init(|| parse(syntax, &whole.text));
    let (offset, end) = (*offset, offset + text.len());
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

/// The syntax for a language name as the diff component spells it.
fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    let alias = match language {
        "text" | NO_SYNTAX => return None,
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

    fn placed(original: &str, modified: &str, patch: &str) -> DiffHighlighter {
        let file = ChangedFile::new(
            FileId::new("m.rs"),
            FileSide::present("m.rs", Content::text(original)),
            FileSide::present("m.rs", Content::text(modified)),
        );
        let mut placements = Placements::default();
        placements.of_file(&file, patch);
        let highlighter = DiffHighlighter::default();
        highlighter.replace(placements);
        highlighter
    }

    fn named<'a>(text: &'a str, names: &Names, name: &str) -> Vec<&'a str> {
        names
            .iter()
            .filter(|(_, named)| *named == name)
            .map(|(range, _)| &text[range.clone()])
            .collect()
    }

    fn marked<'a>(highlighter: &DiffHighlighter, text: &'a str) -> Vec<&'a str> {
        highlighter
            .hunk(text)
            .map(|hunk| hunk.marks.iter().map(|run| &text[run.clone()]).collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_hunk_that_opens_inside_a_string_is_coloured_from_the_whole_file() {
        let modified = SOURCE.replace("total = 1;\n", "total = 1;\n    let more = 2;\n");
        let highlighter = placed(SOURCE, &modified, PATCH);
        let hunk = "two\";\n    let total = 1;\n    let more = 2;\n";

        let names = names("rust", hunk, highlighter.hunk(hunk).as_ref());

        assert_eq!(named(hunk, &names, "string"), vec!["two\""]);
        assert_eq!(named(hunk, &names, "keyword"), vec!["let", "let"]);
    }

    #[test]
    fn a_hunk_with_no_whole_file_is_parsed_alone() {
        let hunk = "two\";\n    let total = 1;\n";

        let names = names("rust", hunk, None);

        assert_eq!(
            named(hunk, &names, "string"),
            vec!["\";\n    let total = 1;\n"]
        );
    }

    #[test]
    fn a_last_line_with_no_line_feed_still_places_its_hunk() {
        let highlighter = placed(
            "let a = 1;\nlet b = 2;",
            "let a = 1;\nlet b = 3;",
            "@@ -1,2 +1,2 @@\n let a = 1;\n-let b = 2;\n+let b = 3;\n\\ No newline at end of file\n",
        );

        for text in ["let a = 1;\nlet b = 2;\n", "let a = 1;\nlet b = 3;\n"] {
            let hunk = highlighter.hunk(text).expect("the hunk is placed");
            assert!(hunk.whole.is_some(), "{text:?} sits in its whole side");
        }
    }

    #[test]
    fn paired_lines_mark_their_changed_words_on_each_side() {
        let original = "a\nlet total = price;\n    keep();\nz\n";
        let modified = "a\nlet total = cost;\n        keep();\nz\n";
        let highlighter = placed(
            original,
            modified,
            "@@ -1,4 +1,4 @@\n a\n-let total = price;\n-    keep();\n+let total = cost;\n+        keep();\n z\n",
        );

        assert_eq!(marked(&highlighter, original), ["price"]);
        assert_eq!(marked(&highlighter, modified), ["cost"]);
    }

    #[test]
    fn a_line_put_in_above_an_edited_one_leaves_the_marks_on_the_edit() {
        let original = "a\nlet total = price * count;\nz\n";
        let modified = "a\n// What the customer pays.\nlet total = cost * count;\nz\n";
        let highlighter = placed(
            original,
            modified,
            "@@ -1,3 +1,4 @@\n a\n-let total = price * count;\n+// What the customer pays.\n+let total = cost * count;\n z\n",
        );

        assert_eq!(marked(&highlighter, original), ["price"]);
        assert_eq!(marked(&highlighter, modified), ["cost"]);
    }

    #[test]
    fn a_file_with_no_syntax_still_gets_its_marks() {
        let highlighter = placed(
            "old words\n",
            "new words\n",
            "@@ -1 +1 @@\n-old words\n+new words\n",
        );
        let colours = Colours {
            syntax: HighlightTheme::default_light(),
            removed: gpui_kit::red(),
            added: gpui_kit::green(),
        };

        let styles = highlighter.highlighter(colours)(NO_SYNTAX, "new words\n");

        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0].0, 0..3);
        assert_eq!(
            styles[0].1.background_color,
            Some(gpui_kit::green().opacity(0.3))
        );
    }
}
