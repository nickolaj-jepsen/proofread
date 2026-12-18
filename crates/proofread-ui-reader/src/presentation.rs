use gpui_kit::component::diff::DiffFile;
use proofread_comparison::{
    ChangedLines, Comparison, ComparisonTools, FileId, LineSpan, MovedLines, PreparedFile, Reach,
    Side,
};

#[derive(Clone)]
pub(crate) struct ShownFile {
    pub file: FileId,
    pub path: String,
    pub document: DiffFile,
    pub changes: Vec<ChangedLines>,
    pub moved: Vec<MovedLines>,
    /// What each change is inside, in the order of `changes`.
    pub scopes: Vec<Option<String>>,
    pub unsupported: Option<String>,
    pub summary: Option<String>,
    pub lines: std::sync::Arc<[crate::lines::PatchLine]>,
    pub one_sided: bool,
    /// How many lines are shown as unchanged that differ in whitespace.
    pub whitespace_hidden: usize,
    /// The version not shown: the one with whitespace hidden, or the whole one.
    pub other: Option<Box<OtherVersion>>,
}

#[derive(Clone)]
pub(crate) struct OtherVersion {
    document: DiffFile,
    changes: Vec<ChangedLines>,
    moved: Vec<MovedLines>,
    scopes: Vec<Option<String>>,
    lines: std::sync::Arc<[crate::lines::PatchLine]>,
    whitespace_hidden: usize,
}

impl OtherVersion {
    fn of(file: &PreparedFile) -> Result<Option<Self>, String> {
        let Some(hidden) = file.whitespace_hidden() else {
            return Ok(None);
        };
        Ok(Some(Self {
            document: parse_for_display(hidden.path(), hidden.patch())?,
            changes: hidden.changes().to_vec(),
            moved: hidden.moved().to_vec(),
            scopes: crate::scope::scopes(hidden.path(), hidden.patch(), hidden.changes()),
            lines: crate::lines::patch_lines(hidden.patch()),
            whitespace_hidden: line_counts(file.changes())
                .0
                .saturating_sub(line_counts(hidden.changes()).0),
        }))
    }
}

/// The lines added and removed.
pub(crate) fn line_counts(changes: &[ChangedLines]) -> (usize, usize) {
    changes.iter().fold((0, 0), |(added, removed), change| {
        (
            added + change.modified().len(),
            removed + change.original().len(),
        )
    })
}

/// The change that is or overlaps another one, or the first after it. A change
/// with no line on a side still has its place there.
fn nearest_change(changes: &[ChangedLines], sought: ChangedLines) -> usize {
    let overlap = |one: LineSpan, other: LineSpan| {
        one.start() < other.start() + other.len() && other.start() < one.start() + one.len()
    };
    changes
        .iter()
        .position(|change| {
            *change == sought
                || overlap(change.original(), sought.original())
                || overlap(change.modified(), sought.modified())
        })
        .or_else(|| {
            changes
                .iter()
                .position(|change| change.modified().start() >= sought.modified().start())
        })
        .unwrap_or_else(|| changes.len().saturating_sub(1))
}

impl ShownFile {
    /// A change of this version, counted among all the file's changes: the
    /// number a place is remembered by, whichever version is shown then.
    pub(crate) fn count_among_all(&self, change: usize) -> usize {
        match (&self.other, self.changes.get(change)) {
            (Some(all), Some(sought)) if self.whitespace_hidden > 0 => {
                nearest_change(&all.changes, *sought)
            }
            _ => change,
        }
    }

    /// The change of this version for one counted among all.
    pub(crate) fn change_counted(&self, among_all: usize) -> usize {
        let change = match &self.other {
            Some(all) if self.whitespace_hidden > 0 => all
                .changes
                .get(among_all)
                .or(all.changes.last())
                .map_or(0, |sought| nearest_change(&self.changes, *sought)),
            _ => among_all,
        };
        change.min(self.changes.len().saturating_sub(1))
    }

    pub(crate) fn line_counts(&self) -> (usize, usize) {
        line_counts(&self.changes)
    }

    /// Whether the file now shows its other version.
    pub(crate) fn hide_whitespace(&mut self, hide: bool) -> bool {
        let hidden_now = self.whitespace_hidden > 0;
        let Some(other) = self.other.as_mut().filter(|_| hide != hidden_now) else {
            return false;
        };
        std::mem::swap(&mut self.document, &mut other.document);
        std::mem::swap(&mut self.changes, &mut other.changes);
        std::mem::swap(&mut self.moved, &mut other.moved);
        std::mem::swap(&mut self.scopes, &mut other.scopes);
        std::mem::swap(&mut self.lines, &mut other.lines);
        std::mem::swap(&mut self.whitespace_hidden, &mut other.whitespace_hidden);
        true
    }
}

fn one_sided(lines: &[crate::lines::PatchLine]) -> bool {
    let none_on = |side| lines.iter().all(|line| line.on(side).is_none());
    !lines.is_empty() && (none_on(Side::Original) || none_on(Side::Modified))
}

#[derive(Clone)]
pub struct ComparisonPresentation {
    reach: Reach,
    shown: Vec<ShownFile>,
    placements: crate::syntax::Placements,
}

impl ComparisonPresentation {
    pub fn prepare(comparison: &Comparison, tools: &ComparisonTools) -> Result<Self, String> {
        Self::reaching(comparison, tools, Reach::around(tools.context_lines()))
    }

    pub(crate) fn reaching(
        comparison: &Comparison,
        tools: &ComparisonTools,
        reach: Reach,
    ) -> Result<Self, String> {
        let Some(tool) = tools.select(comparison) else {
            return Err("No comparison tool can present these changes.".to_owned());
        };
        let prepared = tool.prepare(comparison, &reach);
        let mut order: Vec<_> = prepared.files().iter().collect();
        order.sort_by(|a, b| crate::files::tree_order(a.path(), b.path()));
        let mut documents = Vec::with_capacity(order.len());
        let mut placements = crate::syntax::Placements::default();
        for file in &order {
            if let Some(summary) = file.unsupported_summary() {
                documents.push(parse_for_display(
                    file.path(),
                    &placeholder_patch(file.path(), summary),
                )?);
                continue;
            }
            documents.push(parse_for_display(file.path(), file.patch())?);
            if let Some(changed) = comparison.file(file.file()) {
                placements.of_file(changed, file.patch());
                if let Some(hidden) = file.whitespace_hidden() {
                    placements.of_file_with_whitespace_hidden(changed, hidden.patch());
                }
            }
        }
        let shown = order
            .into_iter()
            .zip(documents)
            .map(|(file, document)| {
                let lines = crate::lines::patch_lines(file.patch());
                Ok(ShownFile {
                    file: file.file().clone(),
                    path: file.path().to_owned(),
                    document,
                    changes: file.changes().to_vec(),
                    moved: file.moved().to_vec(),
                    scopes: crate::scope::scopes(file.path(), file.patch(), file.changes()),
                    unsupported: file.unsupported_summary().map(str::to_owned),
                    summary: file.change_summary().map(str::to_owned),
                    one_sided: one_sided(&lines),
                    lines,
                    whitespace_hidden: 0,
                    other: OtherVersion::of(file)?.map(Box::new),
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            reach,
            shown,
            placements,
        })
    }

    pub(crate) fn reach(&self) -> &Reach {
        &self.reach
    }

    pub fn files(&self) -> Vec<DiffFile> {
        self.shown
            .iter()
            .map(|file| file.document.clone())
            .collect()
    }

    pub(crate) fn shown(&self) -> Vec<ShownFile> {
        self.shown.clone()
    }

    pub(crate) fn placements(&self) -> crate::syntax::Placements {
        self.placements.clone()
    }
}

fn placeholder_patch(path: &str, summary: &str) -> String {
    let side = |prefix: &str| patch_path(&format!("{prefix}/{path}"));
    let sentence: String = summary
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    format!("diff --git {} {}\n# {sentence}\n", side("a"), side("b"))
}

/// A path as a patch header names it: quoted, as Git does, where an unquoted
/// one could be read as several.
fn patch_path(path: &str) -> String {
    let ambiguous = path
        .chars()
        .any(|character| character == '"' || character == '\\' || character.is_control());
    if !ambiguous {
        return path.to_owned();
    }
    let mut quoted = String::from("\"");
    for character in path.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            control if control.is_control() => {
                let mut buffer = [0u8; 4];
                for byte in control.encode_utf8(&mut buffer).as_bytes() {
                    quoted.push_str(&format!("\\{byte:03o}"));
                }
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

pub(crate) fn parse_for_display(path: &str, patch: &str) -> Result<DiffFile, String> {
    let mut parsed =
        DiffFile::parse(patch).map_err(|error| format!("Couldn't prepare {path}: {error}"))?;
    match parsed.len() {
        1 => Ok(with_syntax(parsed.remove(0))),
        count => Err(format!(
            "Couldn't prepare {path}: the tool produced {count} files"
        )),
    }
}

/// Extensions the highlighter knows that the component's list lacks. The
/// highlighter finds a syntax by file extension first, so the extension itself
/// is the language name.
const SYNTAX_EXTENSIONS: [&str; 25] = [
    "nix", "xml", "hs", "dart", "tf", "tfvars", "vue", "ini", "clj", "cljs", "ps1", "r", "ml",
    "mli", "erl", "hrl", "pl", "pm", "jl", "gradle", "groovy", "less", "rst", "tex", "vim",
];

pub(crate) fn syntax_language(path: &str) -> Option<&'static str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    let language = match name.as_str() {
        "dockerfile" | "containerfile" => "dockerfile",
        "cargo.lock" | "poetry.lock" => "toml",
        "justfile" => "make",
        _ => match name.rsplit_once('.').map(|(_, extension)| extension)? {
            extension if SYNTAX_EXTENSIONS.contains(&extension) => SYNTAX_EXTENSIONS
                .iter()
                .find(|known| **known == extension)?,
            "svg" | "xsl" | "plist" | "csproj" => "xml",
            "cfg" => "ini",
            "mk" => "make",
            "zsh" | "fish" => "bash",
            _ => return None,
        },
    };
    Some(language)
}

fn with_syntax(file: DiffFile) -> DiffFile {
    let kit_chose_plain = file.language().as_ref() == "text";
    match syntax_language(file.path().as_ref()) {
        Some(language) if kit_chose_plain => file.with_language(language),
        None if kit_chose_plain => file.with_language(crate::syntax::NO_SYNTAX),
        _ => file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_change_is_current_after_others_are_hidden() {
        let at = |line| ChangedLines::new(LineSpan::new(line, 1), LineSpan::new(line, 1));
        let taken_out = ChangedLines::new(LineSpan::new(15, 3), LineSpan::new(14, 0));
        let all = [at(3), at(10), taken_out, at(20)];
        let left = [at(3), taken_out, at(20)];
        let nearest = |sought| nearest_change(&left, sought);
        assert_eq!(
            all.map(nearest),
            [0, 1, 1, 2],
            "line 10 gives way to the next"
        );
        assert_eq!(left.map(|sought| nearest_change(&all, sought)), [0, 2, 3]);
        assert_eq!(nearest_change(&[], at(3)), 0);
    }

    fn patch_of(path: &str) -> String {
        format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n")
    }

    fn language_of(path: &str) -> String {
        parse_for_display(path, &patch_of(path))
            .expect("a patch parses")
            .language()
            .to_string()
    }

    #[test]
    fn a_known_language_is_recognised_and_an_unknown_one_is_plain() {
        assert_eq!(language_of("src/main.rs"), "rust");
        assert_eq!(language_of("web/app.TS"), "typescript");
        assert_eq!(language_of("flake.nix"), "nix");
        assert_eq!(language_of("docs/Dockerfile"), "dockerfile");
        assert_eq!(language_of("Cargo.lock"), "toml");
        assert_eq!(language_of("notes.unknownext"), crate::syntax::NO_SYNTAX);
        assert_eq!(language_of("LICENSE"), crate::syntax::NO_SYNTAX);
        assert_eq!(language_of("notes.txt"), crate::syntax::NO_SYNTAX);
    }

    #[test]
    fn a_prepared_comparison_hands_every_file_its_language() {
        let review = proofread_sample::SampleReview::new();
        let tools = ComparisonTools::new().with(proofread_text_diff::TextComparisonTool::new());
        let mut known = 0;
        for commit in review.commits() {
            let prepared = ComparisonPresentation::prepare(commit.comparison(), &tools)
                .expect("the sample prepares");
            for file in prepared.files() {
                let expected = parse_for_display(file.path(), &patch_of(file.path()))
                    .unwrap()
                    .language();
                assert_eq!(file.language(), expected, "{}", file.path());
                known += usize::from(file.language().as_ref() != crate::syntax::NO_SYNTAX);
            }
        }
        assert!(known > 0, "the sample has files in a recognised language");
    }

    #[test]
    fn the_component_choice_stands_where_it_already_has_one() {
        assert_eq!(syntax_language("src/lib.rs"), None);
        assert_eq!(language_of("deep.dir/x.py"), "python");
    }
}
