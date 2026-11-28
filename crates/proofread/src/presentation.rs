//! One comparison prepared for display, computed away from the UI thread.
//!
//! Preparing a real repository comparison is expensive: the text tool compares
//! every changed line, and GPUI Kit's Diff parser rebuilds each file's rows.
//! Both belong on the background executor, which is why the result of that work
//! is a value here rather than state inside a view: the owner of the request
//! hands back a [`ComparisonPresentation`], and the detail region applies it
//! only if it is still the comparison the workspace shows.
//!
//! The built-in sample and extension reviews prepare through the same path; only
//! the thread differs.

use gpui_kit::component::diff::DiffFile;
use proofread_review::{ChangedLines, Comparison, ComparisonTools, FileId, Side};

/// One file of a comparison, as navigation sees it.
#[derive(Clone, Debug)]
pub(crate) struct ShownFile {
    pub(crate) file: FileId,
    pub(crate) path: String,
    pub(crate) changes: Vec<ChangedLines>,
    pub(crate) unsupported: Option<String>,
    /// What changed, when the change has no changed text line.
    pub(crate) summary: Option<String>,
    /// The last source line the file's diff draws, which is where the end of
    /// the displayed diff is.
    pub(crate) last_line: Option<(Side, usize)>,
}

/// One file of a comparison the built-in text tool cannot present.
#[derive(Clone, Debug)]
pub(crate) struct UnsupportedFile {
    pub(crate) file: FileId,
    pub(crate) summary: String,
}

/// A comparison ready to draw: parsed diff documents plus the navigation facts
/// and the honest list of files no text presentation covers.
#[derive(Clone)]
pub(crate) struct ComparisonPresentation {
    files: Vec<DiffFile>,
    shown: Vec<ShownFile>,
    unsupported: Vec<UnsupportedFile>,
}

impl ComparisonPresentation {
    /// Prepare a comparison through the registered tools.
    ///
    /// This reads no repository and needs no window, so the caller may run it
    /// on the background executor.
    pub(crate) fn prepare(
        comparison: &Comparison,
        tools: &ComparisonTools,
    ) -> Result<Self, String> {
        let Some(tool) = tools.select(comparison) else {
            return Err("No comparison tool can present these changes.".to_owned());
        };
        let prepared = tool.prepare(comparison);
        let mut files = Vec::with_capacity(prepared.files().len());
        let mut unsupported = Vec::new();
        for file in prepared.files() {
            if let Some(summary) = file.unsupported_summary() {
                unsupported.push(UnsupportedFile {
                    file: file.file().clone(),
                    summary: summary.to_owned(),
                });
                continue;
            }
            let mut parsed = DiffFile::parse(file.patch())
                .map_err(|error| format!("Couldn't prepare {}: {error}", file.path()))?;
            match parsed.len() {
                1 => files.push(parsed.remove(0)),
                _ => {
                    return Err(format!(
                        "Couldn't prepare {}: the tool produced {} files",
                        file.path(),
                        parsed.len()
                    ));
                }
            }
        }
        let shown = prepared
            .files()
            .iter()
            .map(|file| ShownFile {
                file: file.file().clone(),
                path: file.path().to_owned(),
                changes: file.changes().to_vec(),
                unsupported: file.unsupported_summary().map(str::to_owned),
                summary: file.change_summary().map(str::to_owned),
                last_line: last_line(file.patch()),
            })
            .collect();
        Ok(Self {
            files,
            shown,
            unsupported,
        })
    }

    /// The parsed diff documents, in comparison order.
    pub(crate) fn files(&self) -> Vec<DiffFile> {
        self.files.clone()
    }

    /// The navigation rows, in comparison order.
    pub(crate) fn shown(&self) -> Vec<ShownFile> {
        self.shown.clone()
    }

    /// The files no text presentation covers.
    pub(crate) fn unsupported(&self) -> &[UnsupportedFile] {
        &self.unsupported
    }
}

/// The last source line a unified patch draws, by side and one-based number.
///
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

#[cfg(test)]
mod tests {
    use super::*;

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
