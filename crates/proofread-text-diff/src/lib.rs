mod matching;
mod moved;
mod whitespace;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use proofread_comparison::{
    ChangedFile, ChangedLines, Comparison, ComparisonTool, FileId, FileSide, LineSpan,
    PreparedComparison, PreparedFile, Reach, Side,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct TextComparisonTool;

impl TextComparisonTool {
    pub fn new() -> Self {
        Self
    }
}

impl ComparisonTool for TextComparisonTool {
    fn supports(&self, _comparison: &Comparison) -> bool {
        true
    }

    fn prepare(&self, comparison: &Comparison, reach: &Reach) -> PreparedComparison {
        PreparedComparison::new(prepare_files(comparison.files(), reach))
    }
}

/// Each worker can hold one table of [`MAX_LCS_CELLS`], so they are few.
const MAX_WORKERS: usize = 4;

fn prepare_files(files: &[ChangedFile], reach: &Reach) -> Vec<PreparedFile> {
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_WORKERS)
        .min(files.len());
    if workers < 2 {
        return files.iter().map(|file| prepare_file(file, reach)).collect();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut prepared = Vec::new();
        loop {
            let ix = next.fetch_add(1, Ordering::Relaxed);
            let Some(file) = files.get(ix) else {
                return prepared;
            };
            prepared.push((ix, prepare_file(file, reach)));
        }
    };
    let mut prepared = thread::scope(|scope| {
        // This thread works too, so a helper the system refuses only costs time.
        let helpers: Vec<_> = (1..workers)
            .filter_map(|_| thread::Builder::new().spawn_scoped(scope, work).ok())
            .collect();
        let mut prepared = work();
        for helper in helpers {
            match helper.join() {
                Ok(files) => prepared.extend(files),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        prepared
    });
    prepared.sort_unstable_by_key(|(ix, _)| *ix);
    prepared.into_iter().map(|(_, file)| file).collect()
}

/// Texts whose line counts multiply to more than this are not compared with a
/// table of every pair, which keeps the built-in tool's memory bounded.
const MAX_LCS_CELLS: usize = 4_000_000;

fn prepare_file(file: &ChangedFile, reach: &Reach) -> PreparedFile {
    if !side_is_text(file.original()) || !side_is_text(file.modified()) {
        return PreparedFile::unsupported(
            file.id().clone(),
            file.path().to_owned(),
            unsupported_summary(file),
        );
    }
    let original_lines = split_lines(side_text(file.original()));
    let modified_lines = split_lines(side_text(file.modified()));
    let steps = diff_script(&original_lines, &modified_lines);
    let steps = &steps[..steps_to_show(&steps, file.id(), reach)];
    let hidden = whitespace::hidden(&original_lines, &modified_lines, steps);
    // Looked for among the lines that differ in more than whitespace, as a
    // block that was only indented anew is where it was.
    let moved = moved::moved(hidden.as_deref().unwrap_or(steps));
    let patched = |steps: &[Step<'_>]| {
        let (patch, changes) = unified_patch(file, steps);
        let moved = moved::among(&moved, &changes);
        PreparedFile::new(file.id().clone(), file.path().to_owned(), patch, changes)
            .with_moved(moved)
    };
    let mut prepared = patched(steps);
    if let Some(summary) = change_summary(file, prepared.changes()) {
        prepared = prepared.with_change_summary(summary);
    }
    match hidden {
        Some(steps) => prepared.with_whitespace_hidden(patched(&steps)),
        None => prepared,
    }
}

fn change_summary(file: &ChangedFile, changes: &[ChangedLines]) -> Option<String> {
    if !changes.is_empty() {
        return None;
    }
    let path = file.path();
    let (original, modified) = (file.original().version(), file.modified().version());
    match (original, modified) {
        (None, Some(version)) => {
            let mode = mode_phrase(version.mode());
            Some(format!("Added {path} with no text content{mode}"))
        }
        (Some(version), None) => {
            let mode = mode_phrase(version.mode());
            Some(format!("Deleted {path} with no text content{mode}"))
        }
        (Some(original), Some(modified)) => {
            let mut parts = Vec::new();
            if original.path() != modified.path() {
                parts.push(format!("Renamed {} → {}", original.path(), modified.path()));
            }
            match (original.mode(), modified.mode()) {
                (Some(before), Some(after)) if before != after => {
                    parts.push(format!("mode {before} → {after}"));
                }
                _ => {}
            }
            if parts.is_empty() {
                return None;
            }
            parts.push("same content on both sides".to_owned());
            Some(parts.join(" · "))
        }
        (None, None) => None,
    }
}

fn mode_phrase(mode: Option<&str>) -> String {
    mode.map_or_else(String::new, |mode| format!(" (mode {mode})"))
}

fn side_is_text(side: &FileSide) -> bool {
    side.version()
        .is_none_or(|version| version.content().as_text().is_some())
}

fn unsupported_summary(file: &ChangedFile) -> String {
    let moved = match (file.original().version(), file.modified().version()) {
        (Some(original), Some(modified)) if original.path() != modified.path() => {
            format!(" (renamed from {})", original.path())
        }
        _ => String::new(),
    };
    format!(
        "{}{moved} · original: {} · modified: {} — cannot be shown as text",
        file.path(),
        describe_side(file.original()),
        describe_side(file.modified())
    )
}

fn kind_and_size(media_type: &str, schema: &str, size: Option<u64>) -> String {
    let size = size.map_or_else(
        || "size not reported".to_owned(),
        |size| format!("{size} bytes"),
    );
    if schema.starts_with("git/") {
        format!("{media_type} ({size})")
    } else {
        format!("{media_type} ({schema}, {size})")
    }
}

fn describe_side(side: &FileSide) -> String {
    let Some(version) = side.version() else {
        return "absent".to_owned();
    };
    let content = version.content();
    if let Some(unloaded) = content.as_unloaded() {
        if unloaded.later().is_some() {
            return format!("{}, read when the file is opened", unloaded.media_type());
        }
        return format!(
            "{}, content not loaded",
            kind_and_size(unloaded.media_type(), unloaded.schema(), unloaded.size())
        );
    }
    match content.as_artifact() {
        Some(artifact) => kind_and_size(
            artifact.media_type(),
            artifact.schema(),
            Some(artifact.len() as u64),
        ),
        None => format!("text, {} bytes", content.bytes().len()),
    }
}

fn side_text(side: &FileSide) -> &str {
    side.version()
        .and_then(|version| version.content().as_text())
        .unwrap_or("")
}

fn unified_patch(file: &ChangedFile, steps: &[Step<'_>]) -> (String, Vec<ChangedLines>) {
    let original_path = file.original().version().map(|version| version.path());
    let modified_path = file.modified().version().map(|version| version.path());
    let path = modified_path.or(original_path).unwrap_or("");
    let old_name = original_path.unwrap_or(path);
    let new_name = modified_path.unwrap_or(path);
    let original_label = original_path.map_or_else(
        || MISSING_SIDE.to_owned(),
        |path| patch_path(&format!("a/{path}")),
    );
    let modified_label = modified_path.map_or_else(
        || MISSING_SIDE.to_owned(),
        |path| patch_path(&format!("b/{path}")),
    );
    let mut patch = format!(
        "diff --git {} {}\n",
        patch_path(&format!("a/{old_name}")),
        patch_path(&format!("b/{new_name}"))
    );
    patch.push_str(&metadata_headers(
        file.original(),
        file.modified(),
        original_path,
        modified_path,
    ));
    patch.push_str(&format!("--- {original_label}\n+++ {modified_label}\n"));

    let mut changes = Vec::new();
    if let Some(hunk) = whole_file_hunk(steps) {
        patch.push_str(&hunk.header);
        patch.push('\n');
        for line in &hunk.lines {
            patch.push_str(line);
            patch.push('\n');
        }
        changes.extend(hunk.changed);
    }
    (patch, changes)
}

const MISSING_SIDE: &str = "/dev/null";

/// The patch is read by the Diff component's public parser, which treats a
/// path that starts with a quote as a C-escaped quoted token and decodes it,
/// and which cannot parse a header whose path merely ends with a quote.
fn patch_path(path: &str) -> String {
    let ambiguous = path.is_empty()
        || path.chars().any(|character| {
            character == '"'
                || character == '\\'
                || character.is_whitespace()
                || character.is_control()
        });
    if !ambiguous {
        return path.to_owned();
    }
    let mut quoted = String::with_capacity(path.len() + 2);
    quoted.push('"');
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

fn metadata_headers(
    original: &FileSide,
    modified: &FileSide,
    original_path: Option<&str>,
    modified_path: Option<&str>,
) -> String {
    let mut headers = String::new();
    match (original.version(), modified.version()) {
        (None, Some(version)) => {
            if let Some(mode) = version.mode() {
                headers.push_str(&format!("new file mode {mode}\n"));
            }
        }
        (Some(version), None) => {
            if let Some(mode) = version.mode() {
                headers.push_str(&format!("deleted file mode {mode}\n"));
            }
        }
        (Some(before), Some(after)) => {
            if let (Some(old), Some(new)) = (before.mode(), after.mode())
                && old != new
            {
                headers.push_str(&format!("old mode {old}\nnew mode {new}\n"));
            }
            let moved =
                matches!((original_path, modified_path), (Some(old), Some(new)) if old != new);
            if moved {
                if matches!(
                    (before.identity(), after.identity()),
                    (Some(old), Some(new)) if old == new
                ) {
                    headers.push_str("similarity index 100%\n");
                }
                if let (Some(old), Some(new)) = (original_path, modified_path) {
                    headers.push_str(&format!(
                        "rename from {}\nrename to {}\n",
                        patch_path(old),
                        patch_path(new)
                    ));
                }
            }
        }
        (None, None) => {}
    }
    headers
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Line<'a> {
    text: &'a str,
    terminated: bool,
}

fn split_lines(text: &str) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (ix, character) in text.char_indices() {
        if character == '\n' {
            lines.push(Line {
                text: &text[start..ix],
                terminated: true,
            });
            start = ix + 1;
        }
    }
    if start < text.len() {
        lines.push(Line {
            text: &text[start..],
            terminated: false,
        });
    }
    lines
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step<'a> {
    Equal(Line<'a>),
    Delete(Line<'a>),
    Insert(Line<'a>),
}

impl Step<'_> {
    fn is_change(&self) -> bool {
        !matches!(self, Self::Equal(_))
    }
}

/// The steps that keep the paired lines and replace what is between them.
fn steps_between<'a>(
    original: &[Line<'a>],
    modified: &[Line<'a>],
    pairs: &[(usize, usize)],
) -> Vec<Step<'a>> {
    let mut steps = Vec::with_capacity(original.len() + modified.len());
    let (mut old, mut new) = (0, 0);
    for &(old_at, new_at) in pairs {
        steps.extend(original[old..old_at].iter().copied().map(Step::Delete));
        steps.extend(modified[new..new_at].iter().copied().map(Step::Insert));
        steps.push(Step::Equal(modified[new_at]));
        (old, new) = (old_at + 1, new_at + 1);
    }
    steps.extend(original[old..].iter().copied().map(Step::Delete));
    steps.extend(modified[new..].iter().copied().map(Step::Insert));
    steps
}

fn diff_script<'a>(original: &[Line<'a>], modified: &[Line<'a>]) -> Vec<Step<'a>> {
    if original.len().saturating_mul(modified.len()) > MAX_LCS_CELLS {
        let pairs = matching::matches(original, modified, matching::LIMIT);
        return steps_between(original, modified, &pairs);
    }

    let mut steps = Vec::with_capacity(original.len() + modified.len());
    // The walk below always takes a matching pair, and a cell depends only on
    // the lines after it, so the lines both sides start with need no table.
    // The lines they end with do: the walk may match one of them earlier.
    let prefix = original
        .iter()
        .zip(modified)
        .take_while(|(old, new)| old == new)
        .count();
    steps.extend(original[..prefix].iter().copied().map(Step::Equal));
    let (original, modified) = (&original[prefix..], &modified[prefix..]);

    let mut ids = HashMap::new();
    let mut numbered = |lines: &[Line<'a>]| -> Vec<usize> {
        lines
            .iter()
            .map(|line| {
                let next = ids.len();
                *ids.entry(*line).or_insert(next)
            })
            .collect()
    };
    let original_ids = numbered(original);
    let modified_ids = numbered(modified);
    let width = modified.len() + 1;
    let mut common = vec![0u32; (original.len() + 1) * width];
    for old in (0..original.len()).rev() {
        for new in (0..modified.len()).rev() {
            let here = old * width + new;
            common[here] = if original_ids[old] == modified_ids[new] {
                common[(old + 1) * width + new + 1] + 1
            } else {
                common[(old + 1) * width + new].max(common[old * width + new + 1])
            };
        }
    }

    let (mut old, mut new) = (0, 0);
    while old < original.len() && new < modified.len() {
        if original_ids[old] == modified_ids[new] {
            steps.push(Step::Equal(original[old]));
            old += 1;
            new += 1;
        } else if common[(old + 1) * width + new] >= common[old * width + new + 1] {
            steps.push(Step::Delete(original[old]));
            old += 1;
        } else {
            steps.push(Step::Insert(modified[new]));
            new += 1;
        }
    }
    steps.extend(original[old..].iter().copied().map(Step::Delete));
    steps.extend(modified[new..].iter().copied().map(Step::Insert));
    steps
}

struct Hunk {
    header: String,
    lines: Vec<String>,
    changed: Vec<ChangedLines>,
}

/// How many steps a patch is made of: none where nothing changed. No more than
/// the context is kept after the last change, as many lines as the diff view
/// shows around a change, so the file never ends in a fold: the end of the diff
/// is marked under its last line, which a fold would hide. A line asked for by
/// itself is kept however far it is, with what stands before it.
fn steps_to_show(steps: &[Step<'_>], file: &FileId, reach: &Reach) -> usize {
    let Some(last) = steps.iter().rposition(Step::is_change) else {
        return 0;
    };
    let around = reach.context().map_or(steps.len(), |context| {
        (last + 1).saturating_add(context).min(steps.len())
    });
    let furthest = |side| reach.furthest(file, side);
    let (original, modified) = (furthest(Side::Original), furthest(Side::Modified));
    if original.is_none() && modified.is_none() {
        return around;
    }
    let (mut old, mut new) = (0, 0);
    let mut kept = around;
    for (at, step) in steps.iter().enumerate() {
        let on_original = !matches!(step, Step::Insert(_));
        let on_modified = !matches!(step, Step::Delete(_));
        old += usize::from(on_original);
        new += usize::from(on_modified);
        if (on_original && Some(old) == original) || (on_modified && Some(new) == modified) {
            kept = kept.max(at + 1);
        }
    }
    kept
}

/// One hunk of all the steps, from the first line of the file, so the diff
/// view folds the unchanged runs before and between changes and can
/// expand them.
fn whole_file_hunk(steps: &[Step<'_>]) -> Option<Hunk> {
    if steps.is_empty() {
        return None;
    }
    let mut old_count = 0;
    let mut new_count = 0;
    let mut lines = Vec::with_capacity(steps.len());
    let mut changed = Vec::new();
    // The run of changed lines being read: where it starts on each side and
    // how many lines of each it has so far.
    let mut run: Option<(usize, usize, usize, usize)> = None;
    let mut close_run = |run: &mut Option<(usize, usize, usize, usize)>| {
        if let Some((old_at, new_at, old_len, new_len)) = run.take() {
            changed.push(ChangedLines::new(
                LineSpan::new(if old_len == 0 { old_at - 1 } else { old_at }, old_len),
                LineSpan::new(if new_len == 0 { new_at - 1 } else { new_at }, new_len),
            ));
        }
    };
    for step in steps {
        match step {
            Step::Equal(line) => {
                close_run(&mut run);
                old_count += 1;
                new_count += 1;
                push_line(&mut lines, ' ', *line);
            }
            Step::Delete(line) => {
                run.get_or_insert((old_count + 1, new_count + 1, 0, 0)).2 += 1;
                old_count += 1;
                push_line(&mut lines, '-', *line);
            }
            Step::Insert(line) => {
                run.get_or_insert((old_count + 1, new_count + 1, 0, 0)).3 += 1;
                new_count += 1;
                push_line(&mut lines, '+', *line);
            }
        }
    }
    close_run(&mut run);
    let old_start = usize::from(old_count > 0);
    let new_start = usize::from(new_count > 0);
    Some(Hunk {
        header: format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@"),
        lines,
        changed,
    })
}

fn push_line(lines: &mut Vec<String>, sign: char, line: Line<'_>) {
    lines.push(format!("{sign}{}", line.text));
    if !line.terminated {
        lines.push("\\ No newline at end of file".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::CONTEXT_LINES;

    fn prepare(comparison: &Comparison) -> PreparedComparison {
        TextComparisonTool.prepare(comparison, &Reach::around(Some(CONTEXT_LINES)))
    }

    /// The whole table compared as text: what [`diff_script`] must agree with.
    fn plain_diff_script<'a>(original: &[Line<'a>], modified: &[Line<'a>]) -> Vec<Step<'a>> {
        let width = modified.len() + 1;
        let mut common = vec![0u32; (original.len() + 1) * width];
        for old in (0..original.len()).rev() {
            for new in (0..modified.len()).rev() {
                common[old * width + new] = if original[old] == modified[new] {
                    common[(old + 1) * width + new + 1] + 1
                } else {
                    common[(old + 1) * width + new].max(common[old * width + new + 1])
                };
            }
        }
        let mut steps = Vec::new();
        let (mut old, mut new) = (0, 0);
        while old < original.len() && new < modified.len() {
            if original[old] == modified[new] {
                steps.push(Step::Equal(original[old]));
                old += 1;
                new += 1;
            } else if common[(old + 1) * width + new] >= common[old * width + new + 1] {
                steps.push(Step::Delete(original[old]));
                old += 1;
            } else {
                steps.push(Step::Insert(modified[new]));
                new += 1;
            }
        }
        steps.extend(original[old..].iter().copied().map(Step::Delete));
        steps.extend(modified[new..].iter().copied().map(Step::Insert));
        steps
    }

    /// Xorshift: the same inputs on every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, bound: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % bound as u64).unwrap()
        }

        fn lines(&mut self, most: usize, letters: usize) -> Vec<String> {
            (0..self.below(most + 1))
                .map(|_| format!("line {}", self.below(letters)))
                .collect()
        }

        fn text(&mut self, lines: &[String]) -> String {
            let mut text = lines.join("\n");
            if self.below(2) == 0 {
                text.push('\n');
            }
            text
        }
    }

    #[test]
    fn the_shortcuts_choose_the_same_steps_as_the_whole_table() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for round in 0..20_000 {
            let letters = 1 + random.below(6);
            let original = random.lines(14, letters);
            let modified = if round % 2 == 0 {
                random.lines(14, letters)
            } else {
                // An edited copy, so both ends are usually shared.
                let mut lines = original.clone();
                for _ in 0..random.below(4) {
                    let at = random.below(lines.len() + 1);
                    if at < lines.len() && random.below(2) == 0 {
                        lines.remove(at);
                    } else {
                        lines.insert(at, format!("line {}", random.below(letters)));
                    }
                }
                lines
            };
            let (original, modified) = (random.text(&original), random.text(&modified));
            let (old, new) = (split_lines(&original), split_lines(&modified));
            assert_eq!(
                diff_script(&old, &new),
                plain_diff_script(&old, &new),
                "{original:?} against {modified:?}"
            );
        }
    }

    #[test]
    fn files_prepared_together_keep_their_order_and_content() {
        let files: Vec<ChangedFile> = (0..200)
            .map(|ix| {
                let path = format!("src/{ix}.txt");
                // Uneven sizes, so the workers finish out of turn.
                let body = "same\n".repeat((ix * 37) % 300);
                ChangedFile::new(
                    FileId::new(path.clone()),
                    FileSide::present(path.clone(), Content::text(format!("{body}old {ix}\n"))),
                    FileSide::present(path, Content::text(format!("new {ix}\n{body}"))),
                )
            })
            .collect();
        let alone: Vec<PreparedFile> = files
            .iter()
            .map(|file| prepare_file(file, &Reach::around(Some(CONTEXT_LINES))))
            .collect();
        let comparison = Comparison::new(
            ComparisonId::new("test/many"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            files,
        );
        assert_eq!(prepare(&comparison).files(), alone);
    }
    use proofread_comparison::{
        ChangedFile, ComparisonId, Content, FileId, MovedLines, SideFacts, Snapshot, SnapshotId,
    };

    fn comparison_with(original: Option<&str>, modified: Option<&str>) -> PreparedComparison {
        let side = |text: Option<&str>| match text {
            Some(path) => FileSide::present(path, Content::text("old\n")),
            None => FileSide::Missing,
        };
        let modified_side = |path: Option<&str>| match path {
            Some(path) => FileSide::present(path, Content::text("new\n")),
            None => FileSide::Missing,
        };
        let path = modified.or(original).unwrap_or("notes.txt");
        prepare(&Comparison::new(
            ComparisonId::new("test/quoted"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new(path),
                side(original),
                modified_side(modified),
            )],
        ))
    }

    fn comparison(original: Option<&str>, modified: Option<&str>) -> Comparison {
        let side = |text: Option<&str>| match text {
            Some(text) => FileSide::present("notes.txt", Content::text(text)),
            None => FileSide::Missing,
        };
        Comparison::new(
            ComparisonId::new("test/comparison"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("notes.txt"),
                side(original),
                side(modified),
            )],
        )
    }

    fn facted(path: &str, text: &str, identity: &str, mode: &str) -> FileSide {
        FileSide::present_with(
            path,
            Content::text(text),
            SideFacts::new().with_identity(identity).with_mode(mode),
        )
    }

    #[test]
    fn a_pure_rename_is_presented_as_a_rename_instead_of_an_empty_change() {
        let comparison = Comparison::new(
            ComparisonId::new("test/rename"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("journal.txt"),
                facted("notes.txt", "alpha\nbeta\n", "blob-one", "100644"),
                facted("journal.txt", "alpha\nbeta\n", "blob-one", "100644"),
            )],
        );
        let prepared = prepare(&comparison);
        let file = &prepared.files()[0];
        assert!(
            !file.is_unsupported(),
            "a rename is ordinary text the built-in route presents"
        );
        assert_eq!(
            file.patch(),
            "diff --git a/notes.txt b/journal.txt\nsimilarity index 100%\nrename from notes.txt\nrename to journal.txt\n--- a/notes.txt\n+++ b/journal.txt\n"
        );
        assert!(
            file.changes().is_empty(),
            "an exact rename has no changed text line"
        );
    }

    #[test]
    fn a_mode_only_change_names_both_modes_instead_of_showing_no_change() {
        let comparison = Comparison::new(
            ComparisonId::new("test/mode"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("tool.sh"),
                facted("tool.sh", "#!/bin/sh\necho hi\n", "blob-one", "100644"),
                facted("tool.sh", "#!/bin/sh\necho hi\n", "blob-one", "100755"),
            )],
        );
        let prepared = prepare(&comparison);
        let file = &prepared.files()[0];
        assert!(!file.is_unsupported());
        assert_eq!(
            file.patch(),
            "diff --git a/tool.sh b/tool.sh\nold mode 100644\nnew mode 100755\n\
             --- a/tool.sh\n+++ b/tool.sh\n"
        );
        assert!(file.changes().is_empty());
    }

    #[test]
    fn a_rename_that_also_changes_the_text_keeps_its_hunks() {
        let comparison = Comparison::new(
            ComparisonId::new("test/rename-edit"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("journal.txt"),
                facted("notes.txt", "alpha\nbeta\n", "blob-one", "100644"),
                facted("journal.txt", "alpha\nBETA\n", "blob-two", "100644"),
            )],
        );
        let prepared = prepare(&comparison);
        let file = &prepared.files()[0];
        let patch = file.patch();
        assert!(
            patch.starts_with(
                "diff --git a/notes.txt b/journal.txt\nrename from notes.txt\nrename to journal.txt\n"
            ),
            "a moved file names both paths: {patch}"
        );
        assert!(
            patch.contains("-beta\n+    BETA") || patch.contains("-beta\n+BETA"),
            "the edited line is still a changed hunk: {patch}"
        );
        assert_eq!(file.changes().len(), 1);
    }

    #[test]
    fn an_added_file_declares_the_mode_it_was_created_with() {
        let comparison = Comparison::new(
            ComparisonId::new("test/added-mode"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("run.sh"),
                FileSide::Missing,
                facted("run.sh", "#!/bin/sh\n", "blob-one", "100755"),
            )],
        );
        let prepared = prepare(&comparison);
        assert!(
            prepared.files()[0]
                .patch()
                .starts_with("diff --git a/run.sh b/run.sh\nnew file mode 100755\n--- /dev/null\n"),
            "the created file's mode is stated: {}",
            prepared.files()[0].patch()
        );
    }

    #[test]
    fn each_contiguous_run_of_changed_lines_is_one_change_even_inside_one_hunk() {
        // Edits at lines 3, 6 and 7 fall in a single hunk; 3 is one change and
        // 6-7 another, and a pure insertion has an empty original span.
        let original = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\n";
        let modified = "a\nb\nC\nd\ne\nF\nG\nh\ni\nj\nk\nnew\n";
        let prepared = prepare(&comparison(Some(original), Some(modified)));
        let changes = prepared.files()[0].changes();
        let spans: Vec<(usize, usize, usize, usize)> = changes
            .iter()
            .map(|change| {
                (
                    change.original().start(),
                    change.original().len(),
                    change.modified().start(),
                    change.modified().len(),
                )
            })
            .collect();
        assert_eq!(spans, vec![(3, 1, 3, 1), (6, 2, 6, 2), (11, 0, 12, 1)]);
    }

    fn numbered(count: usize, changed: Option<usize>) -> String {
        (1..=count)
            .map(|line| match changed {
                Some(at) if at == line => "changed\n".to_owned(),
                _ => format!("line {line}\n"),
            })
            .collect()
    }

    fn hunk_headers(patch: &str) -> Vec<&str> {
        patch
            .lines()
            .filter(|line| line.starts_with("@@ "))
            .collect()
    }

    #[test]
    fn a_file_is_patched_from_its_start_to_just_past_its_last_change() {
        let original = numbered(40, None);
        let modified = numbered(40, Some(20));
        let prepared = prepare(&comparison(Some(&original), Some(&modified)));
        let file = &prepared.files()[0];
        assert_eq!(hunk_headers(file.patch()), vec!["@@ -1,23 +1,23 @@"]);
        let change = &file.changes()[0];
        assert_eq!(
            (change.original().start(), change.modified().start()),
            (20, 20)
        );
    }

    #[test]
    fn a_patch_reaches_as_far_past_the_last_change_as_the_context_asked_for() {
        let comparison = comparison(Some(&numbered(40, None)), Some(&numbered(40, Some(20))));
        for (context, header) in [
            (Some(10), "@@ -1,30 +1,30 @@"),
            (Some(25), "@@ -1,40 +1,40 @@"),
            (None, "@@ -1,40 +1,40 @@"),
        ] {
            let prepared = TextComparisonTool.prepare(&comparison, &Reach::around(context));
            assert_eq!(hunk_headers(prepared.files()[0].patch()), [header]);
        }
    }

    #[test]
    fn a_patch_reaches_a_line_asked_for_however_far_it_is() {
        // One line more from line 20 on, so the sides number the rest apart.
        let original = numbered(40, None);
        let modified = numbered(40, None).replacen("line 20\n", "line 20\nnew\n", 1);
        let comparison = comparison(Some(&original), Some(&modified));
        let file = comparison.files()[0].id().clone();
        for (side, line, header) in [
            (Side::Modified, 36, "@@ -1,35 +1,36 @@"),
            (Side::Original, 36, "@@ -1,36 +1,37 @@"),
            (Side::Modified, 22, "@@ -1,23 +1,24 @@"),
            (Side::Modified, 400, "@@ -1,23 +1,24 @@"),
        ] {
            let mut reach = Reach::around(Some(CONTEXT_LINES));
            reach.include(&file, side, line);
            let prepared = TextComparisonTool.prepare(&comparison, &reach);
            assert_eq!(hunk_headers(prepared.files()[0].patch()), [header]);
        }
    }

    #[test]
    fn whitespace_can_be_hidden_where_lines_differ_only_in_it() {
        let original = "start\nif ready {\nkeep();\nprice();\n}\nend\na\nb\nc\nd\n";
        let modified = "start\nif ready {\n    keep();\n    cost();\n}\nend  \na\nb\nc\nd\n";
        let prepared = prepare(&comparison(Some(original), Some(modified)));
        let file = &prepared.files()[0];
        let hidden = file.whitespace_hidden().expect("two lines only moved over");

        let one = |line| ChangedLines::new(LineSpan::new(line, 1), LineSpan::new(line, 1));
        assert_eq!(file.changes().len(), 2);
        assert_eq!(hidden.changes(), [one(4)]);
        assert_eq!(
            hunk_headers(hidden.patch()),
            hunk_headers(file.patch()),
            "a place in one is a place in the other"
        );
        assert!(
            hidden
                .patch()
                .contains("\n     keep();\n-price();\n+    cost();\n"),
            "an unchanged line is worded as it is now: {}",
            hidden.patch()
        );
    }

    #[test]
    fn code_indented_anew_has_no_change_left_whatever_its_exact_lines_matched() {
        // The inner bracket of one side is, to the letter, the outer one of the
        // other, and so is each blank line.
        let nested = "fn f() {\n  if a {\n    if b {\n      go();\n    }\n  }\n}\n";
        let prepared = prepare(&comparison(
            Some(nested),
            Some(&nested.replace("  ", "    ")),
        ));
        let hidden = prepared.files()[0].whitespace_hidden().expect("hidden");
        assert_eq!(hidden.changes(), []);

        let functions = "fn one() {\n    first_thing(1);\n    second_thing(2);\n}\n\nfn two() {\n    third_thing(3);\n}\n";
        let wrapped = format!(
            "mod inner {{\n    use super::*;\n\n{}}}\n",
            functions
                .replace("fn", "    fn")
                .replace("    f", "        f")
        );
        let prepared = prepare(&comparison(Some(functions), Some(&wrapped)));
        let file = &prepared.files()[0];
        let hidden = file.whitespace_hidden().expect("hidden");
        assert!(
            hidden
                .changes()
                .iter()
                .all(|change| change.original().is_empty()),
            "only the lines of the wrapping are new: {}",
            hidden.patch()
        );
        assert_eq!(file.moved(), [], "wrapping a function does not move it");
        assert_eq!(hidden.moved(), []);
    }

    #[test]
    fn a_file_changed_only_in_whitespace_has_no_change_once_that_is_hidden() {
        let prepared = prepare(&comparison(Some("a\nb\n"), Some("a\n  b\n")));
        let hidden = prepared.files()[0].whitespace_hidden().expect("hidden");
        assert!(hidden.changes().is_empty());
        assert_eq!(hunk_headers(hidden.patch()), ["@@ -1,2 +1,2 @@"]);
    }

    #[test]
    fn a_change_of_words_has_no_version_with_whitespace_hidden() {
        for (original, modified) in [("a\n", "b\n"), ("a\n", "a\n\n"), ("a", "a\n")] {
            let prepared = prepare(&comparison(Some(original), Some(modified)));
            assert_eq!(prepared.files()[0].whitespace_hidden(), None);
        }
    }

    const BLOCK: &str =
        "fn price(count: usize) -> usize {\n    let total = count * 3;\n\n    total + 1\n}\n";

    #[test]
    fn a_block_put_in_elsewhere_is_moved_even_when_it_is_indented_anew() {
        let rest = numbered(9, None);
        let original = format!("{BLOCK}{rest}");
        let indented = BLOCK.replace("fn", "  fn").replace("    ", "      ");
        let prepared = prepare(&comparison(
            Some(&original),
            Some(&format!("{rest}{indented}")),
        ));

        assert_eq!(
            prepared.files()[0].moved(),
            [MovedLines::new(LineSpan::new(1, 5), LineSpan::new(10, 5))]
        );
    }

    #[test]
    fn a_block_put_in_twice_or_edited_in_place_is_not_called_moved() {
        let rest = numbered(9, None);
        let twice = format!("{rest}{BLOCK}x\n{BLOCK}");
        let indented = BLOCK.replace("\n", "\n  ");
        for (original, modified) in [
            (format!("{BLOCK}{rest}"), twice),
            (format!("{BLOCK}{rest}"), format!("  {indented}\n{rest}")),
            (format!("}}\n}}\n}}\n{rest}"), format!("{rest}}}\n}}\n}}\n")),
        ] {
            let prepared = prepare(&comparison(Some(&original), Some(&modified)));
            assert_eq!(prepared.files()[0].moved(), [], "{modified}");
        }
    }

    #[test]
    fn an_edit_near_each_end_of_a_long_file_is_two_changes_of_one_line() {
        let original = numbered(6_000, None);
        let modified = original
            .replace("line 5\n", "LINE 5\n")
            .replace("line 5995\n", "LINE 5995\n");
        let prepared = prepare(&comparison(Some(&original), Some(&modified)));

        assert_eq!(
            prepared.files()[0].changes(),
            [5, 5995].map(|line| ChangedLines::new(LineSpan::new(line, 1), LineSpan::new(line, 1)))
        );
    }

    #[test]
    fn a_deleted_file_patches_to_the_empty_baseline() {
        let prepared = prepare(&comparison(Some("gone\n"), None));
        let file = &prepared.files()[0];
        assert_eq!(
            file.patch(),
            "diff --git a/notes.txt b/notes.txt\n--- a/notes.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-gone\n"
        );
        assert!(file.changes()[0].modified().is_empty());
    }

    #[test]
    fn an_artifact_is_named_instead_of_patched_as_an_empty_text_change() {
        let content = Content::artifact(
            "application/vnd.test.record",
            "test.record/1",
            [0x50u8, 0x52, 0x52, 0x31],
        );
        let comparison = Comparison::new(
            ComparisonId::new("test/artifact"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("record.bin"),
                FileSide::present("record.bin", content.clone()),
                FileSide::present("record.bin", content),
            )],
        );
        assert!(
            TextComparisonTool.supports(&comparison),
            "the built-in tool remains the fallback presentation"
        );
        let prepared = prepare(&comparison);
        let file = &prepared.files()[0];
        assert!(file.is_unsupported());
        assert_eq!(file.patch(), "", "no text patch is invented");
        assert!(file.changes().is_empty());
        let summary = file.unsupported_summary().expect("a named summary");
        for expected in [
            "record.bin",
            "application/vnd.test.record",
            "test.record/1",
            "4 bytes",
            "cannot be shown as text",
        ] {
            assert!(
                summary.contains(expected),
                "the summary names `{expected}`: {summary}"
            );
        }
    }

    #[test]
    fn a_rename_patch_keeps_both_escaped_paths_distinct() {
        let comparison = Comparison::new(
            ComparisonId::new("test/raw-rename"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("git/file/one"),
                facted(
                    "records/x\\376.record",
                    "moved bytes\n",
                    "blob-one",
                    "100644",
                ),
                facted(
                    "records/x\\375.record",
                    "moved bytes\n",
                    "blob-one",
                    "100644",
                ),
            )],
        );
        let prepared = prepare(&comparison);
        let patch = prepared.files()[0].patch();
        assert!(
            patch.contains("rename from \"records/x\\\\376.record\""),
            "the path it had is kept: {patch}"
        );
        assert!(
            patch.contains("rename to \"records/x\\\\375.record\""),
            "the path it has is kept: {patch}"
        );
    }

    #[test]
    fn a_path_that_would_confuse_the_patch_parser_is_quoted() {
        let quoted = comparison_with(Some("note\""), Some("note\""));
        assert_eq!(
            quoted.files()[0].patch(),
            "diff --git \"a/note\\\"\" \"b/note\\\"\"\n--- \"a/note\\\"\"\n+++ \"b/note\\\"\"\n@@ -1,1 +1,1 @@\n-old\n+new\n"
        );

        let space = comparison_with(Some("notes with space.txt"), Some("notes with space.txt"));
        let patch = space.files()[0].patch();
        assert!(
            patch.starts_with(
                "diff --git \"a/notes with space.txt\" \"b/notes with space.txt\"\n--- \"a/notes with space.txt\"\n+++ \"b/notes with space.txt\"\n"
            ),
            "a spaced path is one quoted token: {patch}"
        );

        let backslash = comparison_with(Some("x\\376.record"), Some("x\\376.record"));
        let patch = backslash.files()[0].patch();
        assert!(
            patch.contains("--- \"a/x\\\\376.record\"\n+++ \"b/x\\\\376.record\"\n"),
            "a backslash is doubled, not read as an escape: {patch}"
        );

        let control = comparison_with(Some("a\tb.txt"), Some("a\tb.txt"));
        assert!(
            control.files()[0]
                .patch()
                .starts_with("diff --git \"a/a\\tb.txt\" \"b/a\\tb.txt\"\n"),
            "a control character is escaped: {}",
            control.files()[0].patch()
        );
    }

    #[test]
    fn a_renamed_artifact_names_the_path_it_had_as_well_as_the_new_one() {
        let bytes = Content::artifact(
            "application/octet-stream",
            "git/blob",
            [0x50u8, 0x52, 0x52, 0x31, 0x00],
        );
        let comparison = Comparison::new(
            ComparisonId::new("test/artifact-rename"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("journal.bin"),
                FileSide::present("notes.bin", bytes.clone()),
                FileSide::present("journal.bin", bytes),
            )],
        );
        let prepared = prepare(&comparison);
        let summary = prepared.files()[0]
            .unsupported_summary()
            .expect("an artifact is named")
            .to_owned();
        assert!(
            summary.contains("journal.bin") && summary.contains("renamed from notes.bin"),
            "the moved artifact keeps the path it had: {summary}"
        );
    }

    #[test]
    fn a_side_the_source_did_not_load_is_named_instead_of_shown_as_an_empty_change() {
        let comparison = Comparison::new(
            ComparisonId::new("test/unloaded"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("image.bin"),
                FileSide::present(
                    "image.bin",
                    Content::unloaded("application/octet-stream", "git/blob", 2_097_152),
                ),
                FileSide::present("image.bin", Content::text("rewritten")),
            )],
        );
        let prepared = prepare(&comparison);
        let file = &prepared.files()[0];
        assert!(
            file.is_unsupported(),
            "content the source did not load is not presented as text"
        );
        assert_eq!(file.patch(), "", "no text patch is invented");
        let summary = file.unsupported_summary().expect("a named summary");
        for expected in [
            "image.bin",
            "application/octet-stream",
            "2097152 bytes",
            "not loaded",
        ] {
            assert!(
                summary.contains(expected),
                "the summary names `{expected}`: {summary}"
            );
        }
        assert!(
            !summary.contains("git/blob"),
            "Git's storage schema is bookkeeping, not something to read: {summary}"
        );
    }

    #[test]
    fn a_side_of_unknown_size_is_not_described_as_empty() {
        let comparison = Comparison::new(
            ComparisonId::new("test/unknown-size"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("broken.bin"),
                FileSide::present(
                    "broken.bin",
                    Content::unloaded_unknown_size(
                        "application/octet-stream",
                        "git/blob/unreadable",
                    ),
                ),
                FileSide::Missing,
            )],
        );
        let prepared = prepare(&comparison);
        let summary = prepared.files()[0]
            .unsupported_summary()
            .expect("a named summary")
            .to_owned();
        assert!(
            summary.contains("size not reported"),
            "the summary does not invent a size: {summary}"
        );
        assert!(
            !summary.contains("0 bytes"),
            "unreadable content is never described as empty: {summary}"
        );
    }

    #[test]
    fn an_added_file_patches_from_the_empty_baseline() {
        let prepared = prepare(&comparison(None, Some("alpha\nbeta\n")));
        let file = &prepared.files()[0];
        assert_eq!(
            file.patch(),
            "diff --git a/notes.txt b/notes.txt\n--- /dev/null\n+++ b/notes.txt\n@@ -0,0 +1,2 @@\n+alpha\n+beta\n"
        );
        assert_eq!(file.changes().len(), 1);
        assert!(file.changes()[0].original().is_empty());
        assert_eq!(file.changes()[0].modified().start(), 1);
        assert_eq!(file.changes()[0].modified().len(), 2);
    }

    #[test]
    fn a_rename_without_changed_text_is_summarised_in_one_line() {
        let comparison = Comparison::new(
            ComparisonId::new("test/rename-summary"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("journal.txt"),
                facted("notes.txt", "alpha\n", "blob-one", "100644"),
                facted("journal.txt", "alpha\n", "blob-one", "100644"),
            )],
        );
        let prepared = prepare(&comparison);
        assert_eq!(
            prepared.files()[0].change_summary(),
            Some("Renamed notes.txt → journal.txt · same content on both sides")
        );
    }

    #[test]
    fn a_mode_only_change_is_summarised_with_both_modes() {
        let comparison = Comparison::new(
            ComparisonId::new("test/mode-summary"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("tool.sh"),
                facted("tool.sh", "#!/bin/sh\n", "blob-one", "100644"),
                facted("tool.sh", "#!/bin/sh\n", "blob-one", "100755"),
            )],
        );
        let prepared = prepare(&comparison);
        assert_eq!(
            prepared.files()[0].change_summary(),
            Some("mode 100644 → 100755 · same content on both sides")
        );
        let edited = prepare(&self::tests::comparison(Some("old\n"), Some("new\n")));
        assert_eq!(edited.files()[0].change_summary(), None);
    }

    #[test]
    fn a_missing_final_newline_is_reported_on_the_side_that_lacks_it() {
        let prepared = prepare(&comparison(Some("old"), Some("new")));
        assert_eq!(
            prepared.files()[0].patch(),
            "diff --git a/notes.txt b/notes.txt\n--- a/notes.txt\n+++ b/notes.txt\n@@ -1,1 +1,1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n"
        );
    }
}
