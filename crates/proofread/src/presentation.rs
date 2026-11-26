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
use proofread_review::{ChangedLines, Comparison, ComparisonTools, FileId};

/// One file of a comparison, as navigation sees it.
#[derive(Clone, Debug)]
pub(crate) struct ShownFile {
    pub(crate) file: FileId,
    pub(crate) path: String,
    pub(crate) changes: Vec<ChangedLines>,
    pub(crate) unsupported: Option<String>,
    /// What changed, when the change has no changed text line.
    pub(crate) summary: Option<String>,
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
