use crate::{Comparison, FileId};

pub trait ComparisonTool {
    fn supports(&self, comparison: &Comparison) -> bool;

    /// Only called after [`ComparisonTool::supports`] returned `true`.
    fn prepare(&self, comparison: &Comparison) -> PreparedComparison;
}

#[derive(Default)]
pub struct ComparisonTools {
    tools: Vec<Box<dyn ComparisonTool + Send + Sync>>,
}

impl ComparisonTools {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, tool: impl ComparisonTool + Send + Sync + 'static) -> Self {
        self.tools.push(Box::new(tool));
        self
    }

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedComparison {
    files: Vec<PreparedFile>,
}

impl PreparedComparison {
    pub fn new(files: impl IntoIterator<Item = PreparedFile>) -> Self {
        Self {
            files: files.into_iter().collect(),
        }
    }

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
    pub fn new(start: usize, len: usize) -> Self {
        Self { start, len }
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangedLines {
    original: LineSpan,
    modified: LineSpan,
}

impl ChangedLines {
    pub fn new(original: LineSpan, modified: LineSpan) -> Self {
        Self { original, modified }
    }

    pub fn original(&self) -> LineSpan {
        self.original
    }

    pub fn modified(&self) -> LineSpan {
        self.modified
    }
}

/// Lines taken out in one place of a file and put in at another. The two spans
/// are as long as each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovedLines {
    original: LineSpan,
    modified: LineSpan,
}

impl MovedLines {
    pub fn new(original: LineSpan, modified: LineSpan) -> Self {
        Self { original, modified }
    }

    pub fn original(&self) -> LineSpan {
        self.original
    }

    pub fn modified(&self) -> LineSpan {
        self.modified
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedFile {
    file: FileId,
    path: String,
    patch: String,
    changes: Vec<ChangedLines>,
    moved: Vec<MovedLines>,
    whitespace_hidden: Option<Box<PreparedFile>>,
    unsupported: Option<String>,
    change_summary: Option<String>,
}

impl PreparedFile {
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
            moved: Vec::new(),
            whitespace_hidden: None,
            unsupported: None,
            change_summary: None,
        }
    }

    pub fn with_change_summary(mut self, summary: impl Into<String>) -> Self {
        self.change_summary = Some(summary.into());
        self
    }

    pub fn with_moved(mut self, moved: impl IntoIterator<Item = MovedLines>) -> Self {
        self.moved = moved.into_iter().collect();
        self
    }

    /// The same file with the lines that differ only in whitespace shown as
    /// unchanged. Its patch covers the same lines of both sides, so a place
    /// in one is a place in the other. Left out where nothing would differ.
    pub fn with_whitespace_hidden(mut self, hidden: PreparedFile) -> Self {
        self.whitespace_hidden = Some(Box::new(hidden));
        self
    }

    pub fn unsupported(file: FileId, path: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            file,
            path: path.into(),
            patch: String::new(),
            changes: Vec::new(),
            moved: Vec::new(),
            whitespace_hidden: None,
            unsupported: Some(summary.into()),
            change_summary: None,
        }
    }

    pub fn file(&self) -> &FileId {
        &self.file
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn patch(&self) -> &str {
        &self.patch
    }

    pub fn changes(&self) -> &[ChangedLines] {
        &self.changes
    }

    pub fn moved(&self) -> &[MovedLines] {
        &self.moved
    }

    pub fn whitespace_hidden(&self) -> Option<&PreparedFile> {
        self.whitespace_hidden.as_deref()
    }

    pub fn is_unsupported(&self) -> bool {
        self.unsupported.is_some()
    }

    pub fn unsupported_summary(&self) -> Option<&str> {
        self.unsupported.as_deref()
    }

    pub fn change_summary(&self) -> Option<&str> {
        self.change_summary.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangedFile, ComparisonId, FileId, FileSide, Snapshot, SnapshotId};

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
