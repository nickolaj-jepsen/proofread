use gpui_kit::component::diff::DiffFile;
use proofread_comparison::{ChangedLines, Comparison, ComparisonTools, FileId, Side};

#[derive(Clone, Debug)]
pub(crate) struct ShownFile {
    pub file: FileId,
    pub path: String,
    pub changes: Vec<ChangedLines>,
    pub unsupported: Option<String>,
    pub summary: Option<String>,
    pub last_line: Option<(Side, usize)>,
    pub lines: std::sync::Arc<[crate::lines::PatchLine]>,
    pub one_sided: bool,
}

fn one_sided(lines: &[crate::lines::PatchLine]) -> bool {
    let none_on = |side| lines.iter().all(|line| line.on(side).is_none());
    !lines.is_empty() && (none_on(Side::Original) || none_on(Side::Modified))
}

#[derive(Clone)]
pub struct ComparisonPresentation {
    files: Vec<DiffFile>,
    shown: Vec<ShownFile>,
    placements: crate::syntax::Placements,
}

impl ComparisonPresentation {
    pub fn prepare(comparison: &Comparison, tools: &ComparisonTools) -> Result<Self, String> {
        let Some(tool) = tools.select(comparison) else {
            return Err("No comparison tool can present these changes.".to_owned());
        };
        let prepared = tool.prepare(comparison);
        let mut order: Vec<_> = prepared.files().iter().collect();
        order.sort_by(|a, b| crate::files::tree_order(a.path(), b.path()));
        let mut files = Vec::with_capacity(order.len());
        let mut placements = crate::syntax::Placements::default();
        for file in &order {
            if let Some(summary) = file.unsupported_summary() {
                files.push(parse_for_display(
                    file.path(),
                    &placeholder_patch(file.path(), summary),
                )?);
                continue;
            }
            files.push(parse_for_display(file.path(), file.patch())?);
            if let Some(changed) = comparison.file(file.file()) {
                placements.of_file(changed, file.patch());
            }
        }
        let shown = order
            .into_iter()
            .map(|file| {
                let lines = crate::lines::patch_lines(file.patch());
                ShownFile {
                    file: file.file().clone(),
                    path: file.path().to_owned(),
                    changes: file.changes().to_vec(),
                    unsupported: file.unsupported_summary().map(str::to_owned),
                    summary: file.change_summary().map(str::to_owned),
                    last_line: last_line(file.patch()),
                    one_sided: one_sided(&lines),
                    lines,
                }
            })
            .collect();
        Ok(Self {
            files,
            shown,
            placements,
        })
    }

    pub fn files(&self) -> Vec<DiffFile> {
        self.files.clone()
    }

    pub(crate) fn shown(&self) -> Vec<ShownFile> {
        self.shown.clone()
    }

    pub(crate) fn placements(&self) -> crate::syntax::Placements {
        self.placements.clone()
    }
}

/// It is read from the last hunk: its header gives where each side's run ends,
/// and the last body line says which side that line is on (a trailing removal
/// is an original line, anything else is a modified one).
fn last_line(patch: &str) -> Option<(Side, usize)> {
    let (header, body) = {
        let at = patch
            .rfind("\n@@ ")
            .map(|at| at + 1)
            .or_else(|| patch.starts_with("@@ ").then_some(0))?;
        let hunk = &patch[at..];
        let (header, body) = hunk.split_once('\n')?;
        (header, body)
    };
    let ranges = header.strip_prefix("@@ -")?.split(" @@").next()?;
    let (original, modified) = ranges.split_once(" +")?;
    let end = |range: &str| -> Option<usize> {
        let (start, count) = match range.split_once(',') {
            Some((start, count)) => (start.parse::<usize>().ok()?, count.parse::<usize>().ok()?),
            None => (range.parse::<usize>().ok()?, 1),
        };
        (count > 0).then(|| start + count - 1)
    };
    let last = body.lines().rfind(|line| !line.starts_with('\\'))?;
    match last.chars().next() {
        Some('-') => end(original).map(|line| (Side::Original, line)),
        _ => end(modified)
            .map(|line| (Side::Modified, line))
            .or_else(|| end(original).map(|line| (Side::Original, line))),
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

    #[test]
    fn the_last_line_of_a_patch_is_found_from_its_last_hunk() {
        let patch = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n\
                     @@ -10,3 +10,4 @@\n x\n+y\n z\n w\n";
        assert_eq!(last_line(patch), Some((Side::Modified, 13)));
    }

    #[test]
    fn a_patch_ending_in_a_removal_ends_on_the_original_side() {
        let patch = "--- a/f\n+++ b/f\n@@ -1,3 +1,1 @@\n a\n-b\n-c\n";
        assert_eq!(last_line(patch), Some((Side::Original, 3)));
    }

    #[test]
    fn a_no_newline_marker_is_not_a_line() {
        let patch = "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n\\ No newline at end of file\n";
        assert_eq!(last_line(patch), Some((Side::Modified, 1)));
    }

    #[test]
    fn a_patch_with_no_hunk_has_no_last_line() {
        assert_eq!(
            last_line("diff --git a/f b/g\nrename from f\nrename to g\n"),
            None
        );
    }
}
