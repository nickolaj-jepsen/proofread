//! Proofread's built-in text comparison tool.
//!
//! The review model hands this tool both explicit sides of every changed file.
//! It computes a unified patch per file, which the workspace renders with GPUI
//! Kit's `Diff` component in split mode. Nothing here depends on GPUI or Git:
//! another tool can replace or precede it through
//! [`proofread_comparison::ComparisonTools`].

use proofread_comparison::{
    ChangedFile, ChangedLines, Comparison, ComparisonTool, FileSide, LineSpan, PreparedComparison,
    PreparedFile,
};

/// Computes a text patch from the two sides of each changed file.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextComparisonTool;

impl TextComparisonTool {
    /// Creates the built-in text tool.
    pub fn new() -> Self {
        Self
    }
}

impl ComparisonTool for TextComparisonTool {
    /// The built-in tool is the fallback presentation: it accepts every
    /// comparison and reports a file it cannot show as text instead of hiding
    /// that file or claiming it has no changes.
    fn supports(&self, _comparison: &Comparison) -> bool {
        true
    }

    fn prepare(&self, comparison: &Comparison) -> PreparedComparison {
        PreparedComparison::new(comparison.files().iter().map(prepare_file))
    }
}

/// Text lines longer than this product are compared as a whole replacement
/// rather than a minimal diff, keeping the built-in tool's memory bounded.
const MAX_LCS_CELLS: usize = 4_000_000;

/// Lines of context around each changed group.
const CONTEXT_LINES: usize = 3;

fn prepare_file(file: &ChangedFile) -> PreparedFile {
    if !side_is_text(file.original()) || !side_is_text(file.modified()) {
        return PreparedFile::unsupported(
            file.id().clone(),
            file.path().to_owned(),
            unsupported_summary(file),
        );
    }
    let (patch, changes) = unified_patch(file);
    let summary = change_summary(file, &changes);
    let prepared = PreparedFile::new(file.id().clone(), file.path().to_owned(), patch, changes);
    match summary {
        Some(summary) => prepared.with_change_summary(summary),
        None => prepared,
    }
}

/// A one-line statement of a change that has no changed text line.
///
/// The patch's headers already say it where the Diff component draws them; this
/// is the same fact in one sentence, so the workspace can name the change beside
/// the comparison and nothing has to claim the file is unchanged. `None` means
/// the changed text lines speak for themselves, or the file is presented some
/// other way.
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

/// A mode named after the content, when the source declared one.
fn mode_phrase(mode: Option<&str>) -> String {
    mode.map_or_else(String::new, |mode| format!(" (mode {mode})"))
}

fn side_is_text(side: &FileSide) -> bool {
    side.version()
        .is_none_or(|version| version.content().as_text().is_some())
}

/// An accurate one-line description of a file this tool cannot show as text.
///
/// A moved artifact names the path it had as well as the one it has: the row is
/// keyed by the modified path, so without that the original path would simply
/// disappear from the description.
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

/// A content type and size, with the storage schema only where it says
/// something a reader can use: Git's own blob schema is bookkeeping.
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

/// A unified patch for one file, with `/dev/null` for a missing side, and the
/// changed groups its hunks cover.
///
/// The patch is ordinary Git form, including the extended headers that describe
/// a change without a textual hunk: a created or deleted file's mode, a mode
/// change, and a pure rename with the same content on both sides. The Diff
/// component already presents those headers accurately, so a file that only
/// changed its mode or its path does not look unchanged.
fn unified_patch(file: &ChangedFile) -> (String, Vec<ChangedLines>) {
    let original_path = file.original().version().map(|version| version.path());
    let modified_path = file.modified().version().map(|version| version.path());
    let original = side_text(file.original());
    let modified = side_text(file.modified());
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

    let original_lines = split_lines(original);
    let modified_lines = split_lines(modified);
    let mut changes = Vec::new();
    for hunk in hunks(diff_script(&original_lines, &modified_lines)) {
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

/// The sentinel a patch uses for the side a file does not have.
const MISSING_SIDE: &str = "/dev/null";

/// Serialises one display path for a unified patch.
///
/// The patch is read by the Diff component's public parser, which treats a
/// path that starts with a quote as a C-escaped quoted token and decodes it,
/// and which cannot parse a header whose path merely ends with a quote. So a
/// display path that contains a quote — or a backslash, whitespace or a control
/// character, all of which are ambiguous in a patch line — is written quoted
/// with those characters escaped. The parser then decodes the token back to
/// exactly this display string: a backslash is doubled so one decode returns
/// one backslash, never an octal byte, and a quote is escaped so it cannot end
/// the token early. Ordinary paths stay unquoted, as in Git's own output.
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

/// The extended headers that describe what changed besides the text.
///
/// Each line states a fact the sides' source declared: the mode a file was
/// created or deleted with, the two modes of a metadata-only change, and — for
/// a file that moved — both paths and, when the content identity is the same on
/// both sides, the exact-rename marker Git uses.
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

/// One source line and whether the file terminates it with a newline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// One step of the line comparison, in output order.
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

/// Longest-common-subsequence line comparison of both sides.
///
/// Above [`MAX_LCS_CELLS`] the sides are compared as a whole replacement, so
/// the tool never allocates an unbounded table.
fn diff_script<'a>(original: &[Line<'a>], modified: &[Line<'a>]) -> Vec<Step<'a>> {
    if original.len().saturating_mul(modified.len()) > MAX_LCS_CELLS {
        let mut steps = Vec::with_capacity(original.len() + modified.len());
        steps.extend(original.iter().copied().map(Step::Delete));
        steps.extend(modified.iter().copied().map(Step::Insert));
        return steps;
    }

    let width = modified.len() + 1;
    let mut common = vec![0u32; (original.len() + 1) * width];
    for old in (0..original.len()).rev() {
        for new in (0..modified.len()).rev() {
            let here = old * width + new;
            common[here] = if original[old] == modified[new] {
                common[(old + 1) * width + new + 1] + 1
            } else {
                common[(old + 1) * width + new].max(common[old * width + new + 1])
            };
        }
    }

    let mut steps = Vec::with_capacity(original.len() + modified.len());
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

/// One emitted hunk: its `@@` header, its body lines, and the changed groups
/// inside it.
///
/// A group is one contiguous run of removed and added lines, which is what a
/// reviewer calls a change; a hunk may hold several, apart by a few unchanged
/// lines.
struct Hunk {
    header: String,
    lines: Vec<String>,
    changed: Vec<ChangedLines>,
}

/// Groups changes into hunks with surrounding context, as a unified diff does.
fn hunks(steps: Vec<Step<'_>>) -> Vec<Hunk> {
    let changes: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.is_change())
        .map(|(ix, _)| ix)
        .collect();
    let Some(&first) = changes.first() else {
        return Vec::new();
    };

    let mut ranges = Vec::new();
    let (mut start, mut last) = (first, first);
    for &change in &changes[1..] {
        if change - last <= 2 * CONTEXT_LINES + 1 {
            last = change;
        } else {
            ranges.push((
                start.saturating_sub(CONTEXT_LINES),
                last + CONTEXT_LINES + 1,
            ));
            (start, last) = (change, change);
        }
    }
    ranges.push((
        start.saturating_sub(CONTEXT_LINES),
        (last + CONTEXT_LINES + 1).min(steps.len()),
    ));

    ranges
        .into_iter()
        .map(|(start, end)| {
            let mut old_before = 0;
            let mut new_before = 0;
            for step in &steps[..start] {
                match step {
                    Step::Equal(_) => {
                        old_before += 1;
                        new_before += 1;
                    }
                    Step::Delete(_) => old_before += 1,
                    Step::Insert(_) => new_before += 1,
                }
            }
            let mut old_count = 0;
            let mut new_count = 0;
            let mut lines = Vec::new();
            let mut changed = Vec::new();
            // The run of changed lines being read: where it starts on each
            // side and how many lines of each it has so far.
            let mut run: Option<(usize, usize, usize, usize)> = None;
            let mut close_run = |run: &mut Option<(usize, usize, usize, usize)>| {
                if let Some((old_at, new_at, old_len, new_len)) = run.take() {
                    changed.push(ChangedLines::new(
                        LineSpan::new(if old_len == 0 { old_at - 1 } else { old_at }, old_len),
                        LineSpan::new(if new_len == 0 { new_at - 1 } else { new_at }, new_len),
                    ));
                }
            };
            for step in &steps[start..end] {
                match step {
                    Step::Equal(line) => {
                        close_run(&mut run);
                        old_count += 1;
                        new_count += 1;
                        push_line(&mut lines, ' ', *line);
                    }
                    Step::Delete(line) => {
                        let at = (old_before + old_count + 1, new_before + new_count + 1);
                        run.get_or_insert((at.0, at.1, 0, 0)).2 += 1;
                        old_count += 1;
                        push_line(&mut lines, '-', *line);
                    }
                    Step::Insert(line) => {
                        let at = (old_before + old_count + 1, new_before + new_count + 1);
                        run.get_or_insert((at.0, at.1, 0, 0)).3 += 1;
                        new_count += 1;
                        push_line(&mut lines, '+', *line);
                    }
                }
            }
            close_run(&mut run);
            let old_start = if old_count == 0 {
                old_before
            } else {
                old_before + 1
            };
            let new_start = if new_count == 0 {
                new_before
            } else {
                new_before + 1
            };
            Hunk {
                header: format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@"),
                lines,
                changed,
            }
        })
        .collect()
}

/// Writes one patch body line and, when the source line lacks a final newline,
/// the marker Git uses to say so.
fn push_line(lines: &mut Vec<String>, sign: char, line: Line<'_>) {
    lines.push(format!("{sign}{}", line.text));
    if !line.terminated {
        lines.push("\\ No newline at end of file".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::{
        ChangedFile, ComparisonId, Content, FileId, SideFacts, Snapshot, SnapshotId,
    };

    /// One modified text file whose both sides have the given path.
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
        TextComparisonTool.prepare(&Comparison::new(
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

    /// One comparison whose single file has the given two sides.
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

    /// One side with the facts a Git-like source declares about it.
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison(Some(original), Some(modified)));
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

    #[test]
    fn a_deleted_file_patches_to_the_empty_baseline() {
        let prepared = TextComparisonTool.prepare(&comparison(Some("gone\n"), None));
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        // The display paths a Git source supplies for invalid bytes are already
        // escaped; the tool must embed them as they are, not normalise them
        // back into one lossy string.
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
        let prepared = TextComparisonTool.prepare(&comparison);
        let patch = prepared.files()[0].patch();
        // The display paths contain backslashes, so each token is quoted and
        // its backslashes doubled: the parser decodes it once, back to the
        // display path, never into an octal byte.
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
        // A really named `note"` cannot be written unquoted: the header would
        // end with a quote and the parser would look for a quoted second path.
        let quoted = comparison_with(Some("note\""), Some("note\""));
        assert_eq!(
            quoted.files()[0].patch(),
            "diff --git \"a/note\\\"\" \"b/note\\\"\"\n--- \"a/note\\\"\"\n+++ \"b/note\\\"\"\n@@ -1,1 +1,1 @@\n-old\n+new\n"
        );

        // A space, a backslash and a control character are each ambiguous in a
        // patch line; quoting escapes them so one decode restores the text.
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

        // A tab cannot appear raw in a patch line; it is written as an escape
        // the parser understands.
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison(None, Some("alpha\nbeta\n")));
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
        let prepared = TextComparisonTool.prepare(&comparison);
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
        let prepared = TextComparisonTool.prepare(&comparison);
        assert_eq!(
            prepared.files()[0].change_summary(),
            Some("mode 100644 → 100755 · same content on both sides")
        );
        // A file with changed text does not need a summary: its hunks speak.
        let edited =
            TextComparisonTool.prepare(&self::tests::comparison(Some("old\n"), Some("new\n")));
        assert_eq!(edited.files()[0].change_summary(), None);
    }

    #[test]
    fn a_missing_final_newline_is_reported_on_the_side_that_lacks_it() {
        let prepared = TextComparisonTool.prepare(&comparison(Some("old"), Some("new")));
        assert_eq!(
            prepared.files()[0].patch(),
            "diff --git a/notes.txt b/notes.txt\n--- a/notes.txt\n+++ b/notes.txt\n@@ -1,1 +1,1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n"
        );
    }
}
