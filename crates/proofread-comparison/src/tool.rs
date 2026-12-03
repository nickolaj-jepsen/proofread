//! Selecting a comparison tool and preparing one comparison's presentation.
//!
//! Computation is separate from view composition: a tool turns review data
//! into a prepared presentation without GPUI, so a native or helper-process
//! implementation can exist later, and the workspace selects a tool through
//! this contract instead of branching per tool or plugin.

use crate::{Comparison, FileId};

/// A contribution that prepares the presentation of comparisons it supports.
pub trait ComparisonTool {
    /// Whether this tool presents the contents of `comparison`.
    ///
    /// The workspace asks its tools in priority order and uses the first one
    /// that says yes.
    fn supports(&self, comparison: &Comparison) -> bool;

    /// Prepares the presentation of a comparison this tool supports.
    ///
    /// Only called after [`ComparisonTool::supports`] returned `true`.
    fn prepare(&self, comparison: &Comparison) -> PreparedComparison;
}

/// The ordered comparison tools the workspace may select, highest priority
/// first.
///
/// Built-in tools are registered here exactly like optional ones; the
/// workspace has no per-tool branch.
///
/// A tool must be `Send + Sync` because the set may be shared with the
/// background executor: preparing a real repository comparison is expensive,
/// so the workspace selects and runs the tool off the UI thread and applies the
/// resulting presentation only if its request is still current.
#[derive(Default)]
pub struct ComparisonTools {
    tools: Vec<Box<dyn ComparisonTool + Send + Sync>>,
}

impl ComparisonTools {
    /// Creates an empty tool set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a tool after the tools already present.
    pub fn with(mut self, tool: impl ComparisonTool + Send + Sync + 'static) -> Self {
        self.tools.push(Box::new(tool));
        self
    }

    /// The highest-priority tool that supports `comparison`.
    pub fn select(&self, comparison: &Comparison) -> Option<&(dyn ComparisonTool + Send + Sync)> {
        self.tools
            .iter()
            .map(Box::as_ref)
            .find(|tool| tool.supports(comparison))
    }
}

impl std::fmt::Debug for ComparisonTools {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComparisonTools")
            .field("tools", &self.tools.len())
            .finish()
    }
}

/// A comparison prepared for display, one entry per changed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedComparison {
    files: Vec<PreparedFile>,
}

impl PreparedComparison {
    /// Creates a prepared comparison from its per-file presentations.
    pub fn new(files: impl IntoIterator<Item = PreparedFile>) -> Self {
        Self {
            files: files.into_iter().collect(),
        }
    }

    /// The per-file presentations, in the comparison's file order.
    pub fn files(&self) -> &[PreparedFile] {
        &self.files
    }
}

/// One run of source lines on one side, one-based and inclusive of `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineSpan {
    start: usize,
    len: usize,
}

impl LineSpan {
    /// Creates a span starting at a one-based source line.
    pub fn new(start: usize, len: usize) -> Self {
        Self { start, len }
    }

    /// The first source line the span covers.
    pub fn start(&self) -> usize {
        self.start
    }

    /// How many source lines the span covers.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the span covers no source line, as for a pure insertion's
    /// original side.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// One changed group, with the lines it touches on each side.
///
/// Navigation targets these groups rather than list positions, so it reaches
/// the same source in any layout of the comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangedLines {
    original: LineSpan,
    modified: LineSpan,
}

impl ChangedLines {
    /// Creates a changed group from its spans on each side.
    pub fn new(original: LineSpan, modified: LineSpan) -> Self {
        Self { original, modified }
    }

    /// The lines the group touches in the original snapshot.
    pub fn original(&self) -> LineSpan {
        self.original
    }

    /// The lines the group touches in the modified snapshot.
    pub fn modified(&self) -> LineSpan {
        self.modified
    }
}

/// One file's prepared presentation.
///
/// A text file carries a unified patch complete enough to show both sides of
/// every change, including an added or deleted file. A file this tool cannot
/// present as text carries an accurate one-line summary instead, so it never
/// looks unchanged merely because its representation is unsupported.
///
/// A change without a changed text line — a pure rename, a mode-only change, a
/// created empty file — carries a one-line change summary. The patch's own
/// headers state it where the presentation draws them; the summary exists so
/// the workspace can name the change near the comparison and to assistive
/// technology, rather than leaving the file looking untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedFile {
    file: FileId,
    path: String,
    patch: String,
    changes: Vec<ChangedLines>,
    unsupported: Option<String>,
    change_summary: Option<String>,
}

impl PreparedFile {
    /// Creates one text file's presentation.
    pub fn new(
        file: FileId,
        path: impl Into<String>,
        patch: impl Into<String>,
        changes: impl IntoIterator<Item = ChangedLines>,
    ) -> Self {
        Self {
            file,
            path: path.into(),
            patch: patch.into(),
            changes: changes.into_iter().collect(),
            unsupported: None,
            change_summary: None,
        }
    }

    /// Adds the one-line statement of what changed, for a file whose patch
    /// carries a change without a changed text line.
    pub fn with_change_summary(mut self, summary: impl Into<String>) -> Self {
        self.change_summary = Some(summary.into());
        self
    }

    /// Creates a presentation for a file this tool cannot show as text.
    ///
    /// The summary states what the file is, not merely that nothing changed.
    pub fn unsupported(file: FileId, path: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            file,
            path: path.into(),
            patch: String::new(),
            changes: Vec::new(),
            unsupported: Some(summary.into()),
            change_summary: None,
        }
    }

    /// The changed file this presentation belongs to.
    pub fn file(&self) -> &FileId {
        &self.file
    }

    /// The path shown for the file.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The file's unified patch, empty for an unsupported presentation.
    pub fn patch(&self) -> &str {
        &self.patch
    }

    /// The file's changed groups, empty for an unsupported presentation.
    pub fn changes(&self) -> &[ChangedLines] {
        &self.changes
    }

    /// Whether this file could not be presented as text.
    pub fn is_unsupported(&self) -> bool {
        self.unsupported.is_some()
    }

    /// Why this file is not shown as text, when it is supported by another
    /// presentation.
    pub fn unsupported_summary(&self) -> Option<&str> {
        self.unsupported.as_deref()
    }

    /// What changed, for a file whose change has no changed text line.
    pub fn change_summary(&self) -> Option<&str> {
        self.change_summary.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangedFile, ComparisonId, FileId, FileSide, Snapshot, SnapshotId};

    /// A tool that presents comparisons by naming itself in its output.
    struct FixtureTool {
        supports: bool,
        name: &'static str,
    }

    impl ComparisonTool for FixtureTool {
        fn supports(&self, _: &Comparison) -> bool {
            self.supports
        }

        fn prepare(&self, _: &Comparison) -> PreparedComparison {
            PreparedComparison::new([PreparedFile::new(FileId::new("fixture"), self.name, "", [])])
        }
    }

    fn comparison() -> Comparison {
        Comparison::new(
            ComparisonId::new("test/comparison"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("notes.txt"),
                FileSide::present("notes.txt", crate::Content::text("old")),
                FileSide::present("notes.txt", crate::Content::text("new")),
            )],
        )
    }

    #[test]
    fn the_first_supporting_tool_presents_a_comparison() {
        let tools = ComparisonTools::new()
            .with(FixtureTool {
                supports: false,
                name: "declined",
            })
            .with(FixtureTool {
                supports: true,
                name: "selected",
            })
            .with(FixtureTool {
                supports: true,
                name: "later",
            });
        let selected = tools
            .select(&comparison())
            .expect("a supporting tool is selected");
        assert_eq!(
            selected.prepare(&comparison()).files()[0].path(),
            "selected"
        );
    }

    #[test]
    fn a_comparison_no_tool_supports_has_no_selection() {
        let tools = ComparisonTools::new().with(FixtureTool {
            supports: false,
            name: "declined",
        });
        assert!(tools.select(&comparison()).is_none());
    }
}
