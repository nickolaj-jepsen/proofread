//! What a server answers, made into what is shown. The server is led by the code
//! it reads, so its answers are taken as no more than places to look at.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::client::{Client, Ready, Trouble};
use crate::folders::plain;
use crate::rust_tests::test_parts;
use crate::servers::{note_of_nothing, note_of_shared};
use crate::{Answer, Ask, Definition, Found, Language, Place, Question, Source, uri};

const MAX_FILE: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_LINE: usize = 400;
/// What is kept before a name far into a long line.
const BEFORE_NAME: usize = 120;
pub(crate) const MAX_EXCERPT: usize = 15;
/// Of the comment above a definition.
const MAX_ABOVE: usize = 12;
pub(crate) const MAX_DEFINITIONS: usize = 50;
pub(crate) const MAX_USES: usize = 500;

const DEFINITION: &str = "textDocument/definition";

/// A question with all that its answer depends on besides the tree.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Asked {
    pub(crate) question: Question,
    /// Empty for a definition.
    first: Arc<[String]>,
}

impl Asked {
    pub(crate) fn of(ask: &Ask) -> Self {
        Self {
            question: ask.question.clone(),
            first: match ask.question {
                Question::Definition(_) => Arc::default(),
                Question::Uses(_) => ask.first.as_slice().into(),
            },
        }
    }
}

impl Found {
    fn in_tree(&self) -> Option<&String> {
        match &self.source {
            Source::Tree(path) => Some(path),
            Source::Outside { .. } => None,
        }
    }
}

/// What an answer is put together from besides the server.
pub(crate) struct Surroundings {
    /// With no link in it.
    pub(crate) tree: PathBuf,
    /// Folders with no link in them, each with its name.
    pub(crate) outside: Vec<(PathBuf, String)>,
    /// Nothing in it is shown but what is in one of `readable`: a server that
    /// the code has taken over could name any file there.
    pub(crate) home: Option<PathBuf>,
    pub(crate) readable: Vec<PathBuf>,
    /// Files of the tree that the server follows in one program of several.
    pub(crate) shared: BTreeSet<String>,
    pub(crate) notes: Vec<String>,
}

impl Surroundings {
    fn may_show(&self, file: &Path) -> bool {
        let is_in = |folder: &PathBuf| file.starts_with(folder);
        !self.home.as_ref().is_some_and(is_in)
            || self.readable.iter().any(is_in)
            || self.outside.iter().any(|(folder, _)| is_in(folder))
    }
}

pub(crate) fn answer(
    client: &Client,
    around: &Surroundings,
    Asked { question, first }: &Asked,
) -> Result<(Answer, Vec<String>), Trouble> {
    let place = question.place();
    let uri = open(client, around, &place.path)?;
    let mut files = Files::default();
    let path = in_tree(&around.tree, &place.path).ok_or_else(|| no_file(&place.path))?;
    let position = files
        .read(&path)
        .and_then(|file| position(&file, place, client.counts_bytes()))
        .ok_or_else(|| {
            Trouble::Refused(format!(
                "{} has no line {} with that name.",
                place.path, place.line
            ))
        })?;
    let mut notes = around.notes.clone();
    if client.wait_until_ready()? == Ready::Unsaid {
        notes.push(format!(
            "{} did not say whether it had read all of the code, so something may be missing.",
            client.name()
        ));
    }
    let asked = json!({ "textDocument": { "uri": uri }, "position": position });
    let mut reader = Reader {
        client,
        around,
        files,
    };
    // It then only says that it knows nothing of the file.
    let with_reason = |trouble| match (trouble, client.load_failure()) {
        (Trouble::Refused(_), Some(why)) => Trouble::Refused(why),
        (trouble, _) => trouble,
    };
    let answer = match question {
        Question::Definition(_) => {
            let answer = client.request(DEFINITION, asked).map_err(with_reason)?;
            let (definitions, left_out) = reader.definitions(&answer);
            notes.extend(match left_out {
                0 => None,
                1 => Some("One definition is not shown: its file can't be read here.".to_owned()),
                many => Some(format!("{many} more definitions are not shown.")),
            });
            if definitions.is_empty()
                && left_out == 0
                && let Some(file) = reader.files.read(&path)
            {
                notes.extend(note_of_nothing(&place.path, &file.text));
            }
            Answer::Definitions(definitions)
        }
        Question::Uses(_) => {
            let shared = &around.shared;
            let language = Language::of_path(&place.path);
            let targets = reader.references(&asked, false).map_err(with_reason)?;
            let targets = match language {
                Some(Language::TypeScript | Language::Python) => {
                    reader.with_imports(&asked, targets, language == Some(Language::Python))
                }
                _ => targets,
            };
            let (uses, left_out) = reader.uses(targets, first);
            let files = std::iter::once(&place.path).chain(uses.iter().filter_map(Found::in_tree));
            let mut touched: BTreeSet<String> = files
                .filter(|file| shared.contains(*file))
                .cloned()
                .collect();
            if touched.is_empty() && !shared.is_empty() {
                let defined = reader.defined_in(asked);
                touched.extend(defined.into_iter().filter(|file| shared.contains(file)));
            }
            if !touched.is_empty() {
                notes.push(note_of_shared(&Vec::from_iter(touched)));
            }
            Answer::Uses { uses, left_out }
        }
    };
    notes.extend(client.load_failure());
    Ok((answer, notes))
}

/// Tells the server what a file of the tree holds, and returns its address.
pub(crate) fn open(client: &Client, around: &Surroundings, path: &str) -> Result<String, Trouble> {
    let file = in_tree(&around.tree, path).ok_or_else(|| no_file(path))?;
    // The path as it was given: the server knows the file by it.
    let uri = uri::of_path(&around.tree.join(path)).ok_or_else(|| no_file(path))?;
    if !client.has_opened(&uri) {
        let bytes = read_bytes(&file, MAX_FILE).ok_or_else(|| no_file(path))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| Trouble::Refused(format!("{path} is not text in UTF-8.")))?;
        client.open(&uri, language_id(path), &text);
    }
    Ok(uri)
}

fn no_file(path: &str) -> Trouble {
    Trouble::Refused(format!("{path} can't be read in this revision."))
}

fn language_id(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "py" | "pyi" => "python",
        "go" => "go",
        "json" => "json",
        _ => "plaintext",
    }
}

/// The real file of a path in the tree, unless it is reached through a link that
/// leads out of it.
fn in_tree(tree: &Path, path: &str) -> Option<PathBuf> {
    use std::path::Component;
    let path = Path::new(path);
    let is_inside = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let file = plain(std::fs::canonicalize(tree.join(path)).ok()?);
    (is_inside && file.starts_with(tree)).then_some(file)
}

/// `None` for what is no regular file, or a larger one.
pub(crate) fn read_bytes(path: &Path, limit: u64) -> Option<Vec<u8>> {
    // Before it is opened: opening a pipe waits for whoever writes to it.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

struct Text {
    text: String,
    /// Where each line begins.
    lines: Vec<usize>,
    tests: Vec<Range<usize>>,
}

impl Text {
    fn new(text: String, is_rust: bool) -> Self {
        let breaks = text.match_indices('\n').map(|(at, _)| at + 1);
        Self {
            lines: std::iter::once(0).chain(breaks).collect(),
            tests: if is_rust {
                test_parts(&text)
            } else {
                Vec::new()
            },
            text,
        }
    }

    /// By its number from zero, without what ends it.
    fn line(&self, number: usize) -> Option<&str> {
        let start = *self.lines.get(number)?;
        let end = self
            .lines
            .get(number + 1)
            .map_or(self.text.len(), |next| next - 1);
        let line = &self.text[start..end];
        Some(line.strip_suffix('\r').unwrap_or(line))
    }

    fn is_test(&self, line: usize, column: usize) -> bool {
        let at = self.lines[line] + column;
        self.tests.iter().any(|part| part.contains(&at))
    }
}

/// The files of one answer, each read once.
#[derive(Default)]
struct Files(HashMap<PathBuf, Option<Rc<Text>>>);

impl Files {
    fn read(&mut self, path: &Path) -> Option<Rc<Text>> {
        if let Some(read) = self.0.get(path) {
            return read.clone();
        }
        // More than a few are only held for a list of uses, which goes through
        // them in order.
        if self.0.len() >= 8 {
            self.0.clear();
        }
        let is_rust = path.extension().is_some_and(|it| it == "rs");
        let read = read_bytes(path, MAX_FILE).map(|bytes| {
            let text = String::from_utf8(bytes)
                .unwrap_or_else(|bytes| String::from_utf8_lossy(bytes.as_bytes()).into_owned());
            Rc::new(Text::new(text, is_rust))
        });
        self.0.insert(path.to_owned(), read.clone());
        read
    }
}

fn position(file: &Text, place: &Place, counts_bytes: bool) -> Option<Value> {
    let number = place.line.checked_sub(1)?;
    let before = file.line(number)?.get(..place.column)?;
    let character = if counts_bytes {
        before.len()
    } else {
        before.encode_utf16().count()
    };
    Some(json!({ "line": number, "character": character }))
}

/// The byte of a line that the server means.
fn byte_of(line: &str, character: usize, counts_bytes: bool) -> usize {
    if counts_bytes {
        return line.floor_char_boundary(character);
    }
    let mut units = 0;
    for (at, found) in line.char_indices() {
        units += found.len_utf16();
        if units > character {
            return at;
        }
    }
    line.len()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Point {
    line: usize,
    character: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    start: Point,
    end: Point,
}

impl Span {
    fn read(value: &Value) -> Option<Self> {
        let point = |value: &Value| {
            Some(Point {
                line: usize::try_from(value["line"].as_u64()?).ok()?,
                character: usize::try_from(value["character"].as_u64()?).ok()?,
            })
        };
        Some(Self {
            start: point(&value["start"])?,
            end: point(&value["end"])?,
        })
    }

    /// It may end where the next line begins.
    fn last_line(&self) -> usize {
        let ends_before = self.end.character == 0 && self.end.line > self.start.line;
        self.end.line - usize::from(ends_before)
    }

    fn contains(&self, point: Point) -> bool {
        self.start <= point && point <= self.end
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Target {
    /// What is in the tree before what is not.
    is_outside: bool,
    path: PathBuf,
    name: Span,
    /// All of what the name stands for, when the server says.
    whole: Option<Span>,
}

impl Target {
    fn spot(&self) -> Spot {
        (self.path.clone(), self.name)
    }
}

type Spot = (PathBuf, Span);

/// What a server refers to, and how many places more that cannot be read.
struct Targets {
    all: BTreeSet<Target>,
    left_out: usize,
}

struct Reader<'a> {
    client: &'a Client,
    around: &'a Surroundings,
    files: Files,
}

impl Reader<'_> {
    fn definitions(&mut self, answer: &Value) -> (Vec<Definition>, usize) {
        let mut targets: Vec<Target> = Vec::new();
        let mut left_out = 0;
        for value in listed(answer) {
            match self.target(value) {
                Some(target) if targets.contains(&target) => {}
                Some(target) if targets.len() < MAX_DEFINITIONS => targets.push(target),
                _ => left_out += 1,
            }
        }
        let mut definitions: Vec<Definition> = Vec::new();
        for target in targets {
            match self.definition(&target) {
                Some(new) if definitions.iter().any(|old| old.found == new.found) => {}
                Some(definition) => definitions.push(definition),
                None => left_out += 1,
            }
        }
        (definitions, left_out)
    }

    /// The files of the tree that define a name. None without an answer: it is
    /// not what was asked for.
    fn defined_in(&self, asked: Value) -> Vec<String> {
        let answer = self.client.request(DEFINITION, asked);
        listed(&answer.unwrap_or_default())
            .iter()
            .take(MAX_DEFINITIONS)
            .filter_map(|value| match self.source(&self.target(value)?.path)?.0 {
                Source::Tree(path) => Some(path),
                Source::Outside { .. } => None,
            })
            .collect()
    }

    fn references(&self, asked: &Value, with_declarations: bool) -> Result<Targets, Trouble> {
        let mut asked = asked.clone();
        asked["context"] = json!({ "includeDeclaration": with_declarations });
        let answer = self.client.request("textDocument/references", asked)?;
        let mut targets = Targets {
            all: BTreeSet::new(),
            left_out: 0,
        };
        for value in listed(&answer) {
            match self.target(value) {
                Some(target) => {
                    targets.all.insert(target);
                }
                None => targets.left_out += 1,
            }
        }
        Ok(targets)
    }

    /// The uses with the places that import the name, which some servers count
    /// as declarations: those of them that are in another file than a
    /// definition and lead on. What implements the name leads to itself. When
    /// that cannot be asked, the uses are as they were.
    ///
    /// A name that is `set_again` has a definition at each place, and those
    /// after the first are uses to the server.
    fn with_imports(&self, asked: &Value, uses: Targets, set_again: bool) -> Targets {
        let Some(led_to) = self.leads_to(asked).filter(|it| !it.is_empty()) else {
            return uses;
        };
        let Ok(mut with_declarations) = self.references(asked, true) else {
            return uses;
        };
        let mut definitions = BTreeSet::new();
        for spot in led_to.into_iter().take(MAX_DEFINITIONS) {
            // `{ name }` leads to the import of the name and no further.
            let further = self
                .asked_at(&spot)
                .and_then(|asked| self.leads_to(&asked))
                .filter(|further| !further.is_empty() && !further.contains(&spot));
            match further {
                Some(further) => definitions.extend(further),
                None => {
                    definitions.insert(spot);
                }
            }
        }
        let files: HashSet<&PathBuf> = definitions.iter().map(|(file, _)| file).collect();
        with_declarations.all.retain(|it| {
            if uses.all.contains(it) {
                set_again || !definitions.contains(&it.spot())
            } else {
                !files.contains(&it.path) && !self.is_its_own_definition(it)
            }
        });
        with_declarations
    }

    fn is_its_own_definition(&self, target: &Target) -> bool {
        let spot = target.spot();
        self.asked_at(&spot)
            .and_then(|asked| self.leads_to(&asked))
            .is_some_and(|led_to| led_to.contains(&spot))
    }

    /// `None` when it cannot be asked.
    fn leads_to(&self, asked: &Value) -> Option<BTreeSet<Spot>> {
        let answer = self.client.request(DEFINITION, asked.clone()).ok()?;
        let targets = listed(&answer)
            .iter()
            .filter_map(|value| self.target(value));
        Some(targets.map(|target| target.spot()).collect())
    }

    fn asked_at(&self, (path, name): &Spot) -> Option<Value> {
        let Point { line, character } = name.start;
        Some(json!({
            "textDocument": { "uri": uri::of_path(path)? },
            "position": { "line": line, "character": character },
        }))
    }

    /// Those in the files of `first` before others, so that they are not the
    /// ones that are left out.
    fn uses(&mut self, targets: Targets, first: &[String]) -> (Vec<Found>, usize) {
        let mut left_out = targets.left_out;
        let first: HashSet<PathBuf> = first.iter().map(|it| self.around.tree.join(it)).collect();
        let mut files: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let mut in_order = BTreeSet::new();
        for mut target in targets.all {
            // The same file may have been named by several paths.
            let file = files
                .entry(target.path)
                .or_insert_with_key(|path| Some(self.source(path)?.1));
            let Some(file) = file else {
                left_out += 1;
                continue;
            };
            target.path = file.clone();
            target.is_outside = !file.starts_with(&self.around.tree);
            let is_later = !first.contains(file);
            in_order.insert((target.is_outside, is_later, target));
        }
        let mut uses: Vec<Found> = Vec::new();
        for (_, _, target) in in_order {
            let found = if uses.len() < MAX_USES {
                self.found(&target)
            } else {
                None
            };
            match found {
                Some((found, _)) if !found.name.is_empty() => uses.push(found),
                _ => left_out += 1,
            }
        }
        (uses, left_out)
    }

    fn target(&self, value: &Value) -> Option<Target> {
        let (uri, name, whole) = if value.get("targetUri").is_some() {
            (
                &value["targetUri"],
                &value["targetSelectionRange"],
                Span::read(&value["targetRange"]),
            )
        } else {
            (&value["uri"], &value["range"], None)
        };
        let path = plain(uri::to_path(uri.as_str()?)?);
        let name = Span::read(name)?;
        Some(Target {
            is_outside: !path.starts_with(&self.around.tree),
            path,
            name,
            whole: whole.filter(|whole| *whole != name),
        })
    }

    fn found(&mut self, target: &Target) -> Option<(Found, Rc<Text>)> {
        let (source, file) = self.source(&target.path)?;
        let file = self.files.read(&file)?;
        let number = target.name.start.line;
        let line = file.line(number)?;
        let byte = |point: Point| byte_of(line, point.character, self.client.counts_bytes());
        let start = byte(target.name.start);
        let end = if target.name.end.line == number {
            byte(target.name.end).max(start)
        } else {
            line.len()
        };
        let (text, name) = cut(line, start..end);
        let is_test = match &source {
            Source::Tree(path) => is_test_path(path) || file.is_test(number, start),
            Source::Outside { .. } => false,
        };
        let found = Found {
            source,
            line: number + 1,
            name,
            text,
            is_test,
        };
        Some((found, file))
    }

    /// What it is called, and the file to read. Paths that are not text are left
    /// out: they could not be sent on from another computer.
    fn source(&self, path: &Path) -> Option<(Source, PathBuf)> {
        if let Ok(inside) = path.strip_prefix(&self.around.tree) {
            let inside = inside.to_str()?;
            let file = in_tree(&self.around.tree, inside)?;
            // Where it is and not the link that leads there: a tree object is
            // read without following any.
            let inside = file.strip_prefix(&self.around.tree).ok()?.to_str()?;
            let inside = if cfg!(windows) {
                inside.replace('\\', "/")
            } else {
                inside.to_owned()
            };
            return Some((Source::Tree(inside), file));
        }
        let file = plain(std::fs::canonicalize(path).ok()?);
        // Through a link of its own, or of the server's, back into the tree.
        if file.starts_with(&self.around.tree) {
            return self.source(&file);
        }
        if !self.around.may_show(&file) {
            return None;
        }
        let source = Source::Outside {
            label: label(&self.around.outside, &file)?,
            path: {
                file.to_str()?;
                file.clone()
            },
        };
        Some((source, file))
    }

    fn definition(&mut self, target: &Target) -> Option<Definition> {
        let (found, file) = self.found(target)?;
        let name = target.name.start.line;
        let whole = target
            .whole
            .or_else(|| self.whole(target))
            .filter(|whole| (whole.start.line..=whole.last_line()).contains(&name))
            .map(|whole| whole.start.line..=whole.last_line())
            .unwrap_or_else(|| name..=block_end(&file, name));
        let mut first = *whole.start();
        if name - first >= MAX_EXCERPT {
            // More comes before the name than there is room for.
            first = name - 3;
        } else {
            let above = first_above(
                &file,
                target.path.to_str().and_then(Language::of_path),
                first,
            );
            first = above.max((name + 1).saturating_sub(MAX_EXCERPT));
        }
        let last = (*whole.end()).min(first + MAX_EXCERPT - 1);
        let excerpt = (first..=last)
            .map_while(|number| {
                if number == name {
                    return Some(found.text.clone());
                }
                file.line(number).map(|line| cut(line, 0..0).0)
            })
            .collect();
        Some(Definition {
            first_line: first + 1,
            excerpt,
            found,
        })
    }

    /// Asked for where the server only names the name.
    fn whole(&self, target: &Target) -> Option<Span> {
        let uri = uri::of_path(&target.path)?;
        let asked = json!({ "textDocument": { "uri": uri } });
        // Without an answer a guess has to do.
        let symbols = self
            .client
            .request("textDocument/documentSymbol", asked)
            .ok()?;
        symbol_named_at(&symbols, target.name.start)
    }
}

/// One, several or none.
fn listed(answer: &Value) -> &[Value] {
    match answer {
        Value::Array(all) => all,
        Value::Null => &[],
        one => std::slice::from_ref(one),
    }
}

fn symbol_named_at(symbols: &Value, name: Point) -> Option<Span> {
    let mut found: Option<Span> = None;
    let mut all: Vec<&Value> = listed(symbols).iter().collect();
    while let Some(symbol) = all.pop() {
        all.extend(symbol["children"].as_array().into_iter().flatten());
        let is_named_there =
            Span::read(&symbol["selectionRange"]).is_some_and(|it| it.contains(name));
        if is_named_there && let Some(span) = Span::read(&symbol["range"]) {
            // The innermost.
            if found.is_none_or(|found| span.start >= found.start && span.end <= found.end) {
                found = Some(span);
            }
        }
    }
    found
}

/// The last line of what begins on a line, by how far those after it are
/// indented.
fn block_end(file: &Text, first: usize) -> usize {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let Some(around) = file.line(first).map(indent) else {
        return first;
    };
    let mut last = first;
    for number in first + 1..first + MAX_EXCERPT {
        let Some(line) = file.line(number) else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let is_end = indent(line) == around && line.trim_start().starts_with(['}', ')', ']']);
        if indent(line) > around || is_end {
            last = number;
        }
        if indent(line) <= around && !(is_end && line.trim_end().ends_with(['{', '(', '['])) {
            break;
        }
    }
    last
}

/// The first line of the comments and attributes that stand directly above a
/// line, of which servers often say nothing.
fn first_above(file: &Text, language: Option<Language>, line: usize) -> usize {
    let mut first = line;
    while line - first < MAX_ABOVE
        && let Some(above) = first
            .checked_sub(1)
            .and_then(|last| note_that_ends_on(file, language, last))
    {
        first = above;
    }
    first.max(line.saturating_sub(MAX_ABOVE))
}

/// The line on which the comment, decorator or attribute begins that ends on
/// this one.
fn note_that_ends_on(file: &Text, language: Option<Language>, last: usize) -> Option<usize> {
    let line = |number| file.line(number).map(str::trim);
    let is_whole = |line: &str| match language {
        Some(Language::Python) => line.starts_with(['#', '@']),
        // The attribute of something on its own line belongs to that.
        Some(Language::Rust) => {
            line.starts_with("//") || line.starts_with("#[") && line.ends_with(']')
        }
        Some(Language::TypeScript | Language::Go) => line.starts_with("//"),
        None => false,
    };
    let text = line(last)?;
    if is_whole(text) {
        return Some(last);
    }
    if matches!(language, None | Some(Language::Python)) || !text.ends_with("*/") {
        return None;
    }
    let start = (0..=last)
        .rev()
        .find(|number| line(*number).is_some_and(|line| line.contains("/*")))?;
    let is_one = line(start)?.starts_with("/*")
        && !(start..last).any(|number| line(number).is_some_and(|line| line.contains("*/")));
    is_one.then_some(start)
}

/// At most `MAX_LINE` bytes of a line that have the name in them.
fn cut(line: &str, name: Range<usize>) -> (String, Range<usize>) {
    if line.len() <= MAX_LINE {
        return (line.to_owned(), name);
    }
    let start = if name.end <= MAX_LINE {
        0
    } else {
        let room = MAX_LINE.saturating_sub(name.len()).min(BEFORE_NAME);
        line.ceil_char_boundary(name.start - room.min(name.start))
    };
    let end = line.floor_char_boundary(start + MAX_LINE);
    let name = name.start - start..name.end.min(end) - start;
    (line[start..end].to_owned(), name)
}

fn label(outside: &[(PathBuf, String)], path: &Path) -> Option<String> {
    let known = outside
        .iter()
        .filter(|(folder, _)| path.starts_with(folder))
        .max_by_key(|(folder, _)| folder.components().count());
    let label = match known {
        Some((folder, name)) => {
            let rest = path.strip_prefix(folder).ok()?;
            // Ty keeps typeshed under the commit it is from.
            let mut parts = rest.components();
            let is_commit = parts
                .next()
                .and_then(|part| part.as_os_str().to_str())
                .is_some_and(is_full_commit);
            let rest = if is_commit { parts.as_path() } else { rest }.to_str()?;
            let between = if name.is_empty() || name.ends_with('/') {
                ""
            } else {
                "/"
            };
            format!("{name}{between}{rest}")
        }
        None => {
            let parts: Option<Vec<_>> = path
                .components()
                .filter(|part| matches!(part, std::path::Component::Normal(_)))
                .map(|part| part.as_os_str().to_str())
                .collect();
            let parts = parts?;
            parts[parts.len().saturating_sub(4)..].join("/")
        }
    };
    Some(if cfg!(windows) {
        label.replace('\\', "/")
    } else {
        label
    })
}

fn is_full_commit(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_test_path(path: &str) -> bool {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let is_in_folder = folders
        .split('/')
        .any(|folder| matches!(folder, "tests" | "test" | "__tests__" | "benches"));
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    is_in_folder
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
        || match extension {
            "go" => stem.ends_with("_test"),
            "py" => stem.starts_with("test_") || stem.ends_with("_test") || stem == "conftest",
            // The file of a `#[cfg(test)] mod tests;`, which says so elsewhere.
            "rs" => stem == "tests",
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_and_utf_16_name_the_same_place() {
        let text = Text::new("a\r\n\"é𝄞\" name(\r\n".to_owned(), false);
        let line = text.line(1).unwrap();
        let byte = line.find("name").unwrap();
        let place = Place {
            path: String::new(),
            line: 2,
            column: byte,
        };
        let position = |counts| position(&text, &place, counts).unwrap()["character"].clone();
        assert_eq!(position(true), json!(9));
        assert_eq!(position(false), json!(6));
        assert_eq!(byte_of(line, 9, true), byte);
        assert_eq!(byte_of(line, 6, false), byte);
        // In the middle of a character, and past the end.
        assert_eq!(byte_of(line, 3, false), 3);
        assert_eq!(byte_of(line, 5, true), 3);
        assert_eq!(byte_of(line, 999, false), line.len());
        assert_eq!(byte_of(line, 999, true), line.len());
        assert!(line.ends_with('('));
    }

    #[test]
    fn a_place_that_is_not_in_the_file_is_none() {
        let text = Text::new("é\nb".to_owned(), false);
        let at = |line, column| {
            let path = String::new();
            position(&text, &Place { path, line, column }, true)
        };
        assert!(at(1, 0).is_some() && at(1, 2).is_some() && at(2, 1).is_some());
        assert_eq!(
            [at(0, 0), at(1, 1), at(1, 3), at(3, 0)],
            [None, None, None, None]
        );
    }

    #[test]
    fn a_long_line_is_cut_with_the_name_inside() {
        let line = format!("{}name{}", "é".repeat(500), "ø".repeat(500));
        for name in [0..2, 100..104, 1000..1004, 1996..2004, 390..410, 0..2004] {
            let (text, cut) = cut(&line, name.clone());
            assert!(text.len() <= MAX_LINE, "{name:?}");
            let whole = &line[name.clone()];
            assert!(whole.starts_with(&text[cut.clone()]), "{name:?}");
            assert!(name.len() > MAX_LINE || cut.len() == name.len(), "{name:?}");
        }
        assert_eq!(cut("short", 1..2), ("short".to_owned(), 1..2));
    }

    #[test]
    fn a_dependency_is_named_by_the_nearest_folder() {
        let outside = [
            ("/c/registry", "registry"),
            ("/c/registry/serde-1.0.219", "serde 1.0.219"),
            ("/go", ""),
            ("/ty/typeshed", "typeshed/"),
        ]
        .map(|(folder, name)| (PathBuf::from(folder), name.to_owned()));
        let label = |path: &str| label(&outside, Path::new(path)).unwrap();
        assert_eq!(
            label("/c/registry/serde-1.0.219/src/lib.rs"),
            "serde 1.0.219/src/lib.rs"
        );
        assert_eq!(label("/c/registry/x/lib.rs"), "registry/x/lib.rs");
        let commit = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            label(&format!("/ty/typeshed/{commit}/stdlib/builtins.pyi")),
            "typeshed/stdlib/builtins.pyi"
        );
        assert_eq!(label("/go/src/fmt/print.go"), "src/fmt/print.go");
        assert_eq!(label("/usr/lib/python3/json/a.py"), "lib/python3/json/a.py");
        assert_eq!(label("/a.py"), "a.py");
    }

    #[test]
    fn tests_are_known_by_their_paths() {
        for path in [
            "crates/a/tests/b.rs",
            "tests/a.py",
            "test/a.js",
            "src/__tests__/a.ts",
            "benches/a.rs",
            "a/b_test.go",
            "test_a.py",
            "a_test.py",
            "a/conftest.py",
            "a.test.tsx",
            "a.spec.ts",
            "src/a/tests.rs",
        ] {
            assert!(is_test_path(path), "{path}");
        }
        for path in [
            "src/testing.rs",
            "contests/a.py",
            "latest.go",
            "tests.py",
            "test.rs/a.rs",
        ] {
            assert!(!is_test_path(path), "{path}");
        }
    }

    #[test]
    fn a_block_ends_with_its_indentation() {
        let file = Text::new(
            "func A() {\n\ta()\n\n\tb()\n}\nfunc B() {}\nx = 1\ny = 2\nif a {\n\tb\n} else {\n\tc\n}\nz".to_owned(),
            false,
        );
        let ends = [0, 5, 6, 8].map(|first| block_end(&file, first));
        assert_eq!(ends, [4, 5, 6, 12]);
    }
}
