//! Proofread's built-in deterministic sample review.
//!
//! The sample is what the workspace opens when no repository is available: a
//! small, fixed history of commits with real metadata and real multi-file
//! comparisons. It is sample data, and its [`ReviewSource`] says so, so the
//! workspace never presents it as an opened repository.
//!
//! The data is immutable and deterministic: the same catalog every run, no
//! filesystem, Git, or clock input.

use proofread_comparison::{
    ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, Snapshot, SnapshotId,
};
use proofread_review_id::{ReviewSource, ReviewSourceId, SourceProvenance};

/// The sample source's stable identity.
pub const SAMPLE_SOURCE_ID: &str = "sample/review";

/// The title the workspace shows for the sample source.
pub const SAMPLE_SOURCE_TITLE: &str = "Sample review";

/// The path of the sample's structured review record.
///
/// This is deliberately not a text file: the built-in text comparison says so,
/// and a specialized plugin tool parses its opaque bytes through the approved
/// content contract.
pub const REVIEW_RECORD_PATH: &str = "fixtures/review.record";

/// The media type the sample declares for the review record bytes.
pub const REVIEW_RECORD_MEDIA: &str = "application/vnd.proofread.review-record";

/// The schema the sample declares for the review record bytes.
pub const REVIEW_RECORD_SCHEMA: &str = "proofread.review-record/1";

/// Metadata shown with one sample commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitMetadata {
    short_id: String,
    author: String,
    authored_at: String,
    subject: String,
    body: String,
}

impl CommitMetadata {
    fn new(short_id: &str, author: &str, authored_at: &str, subject: &str, body: &str) -> Self {
        Self {
            short_id: short_id.to_owned(),
            author: author.to_owned(),
            authored_at: authored_at.to_owned(),
            subject: subject.to_owned(),
            body: body.to_owned(),
        }
    }

    /// The abbreviated commit identity shown beside the message.
    pub fn short_id(&self) -> &str {
        &self.short_id
    }

    /// Who authored the commit.
    pub fn author(&self) -> &str {
        &self.author
    }

    /// When the commit was authored, as the source recorded it.
    pub fn authored_at(&self) -> &str {
        &self.authored_at
    }

    /// The commit's first line.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The commit's remaining message.
    pub fn body(&self) -> &str {
        &self.body
    }
}

/// One sample commit: its metadata and the comparison its parent review uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleCommit {
    metadata: CommitMetadata,
    comparison: Comparison,
}

impl SampleCommit {
    /// The commit's metadata and message.
    pub fn metadata(&self) -> &CommitMetadata {
        &self.metadata
    }

    /// The explicit original/modified pair this commit is reviewed with.
    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }
}

/// The deterministic sample review: its source identity and ordered commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleReview {
    source: ReviewSource,
    commits: Vec<SampleCommit>,
}

impl SampleReview {
    /// Builds the built-in sample review.
    pub fn new() -> Self {
        let source = ReviewSource::new(
            ReviewSourceId::new(SAMPLE_SOURCE_ID),
            SAMPLE_SOURCE_TITLE,
            SourceProvenance::Sample,
        );
        Self {
            source,
            commits: vec![
                open_a_native_window(),
                split_the_workspace(),
                derive_pane_minima(),
                explain_the_sample(),
                add_the_review_record(),
                update_the_review_record(),
                revise_the_review_record(),
            ],
        }
    }

    /// The review source, which states that this data is a sample.
    pub fn source(&self) -> &ReviewSource {
        &self.source
    }

    /// The commits, newest last, as a local history is read.
    pub fn commits(&self) -> &[SampleCommit] {
        &self.commits
    }

    /// One commit by its comparison identity.
    pub fn commit(&self, id: &ComparisonId) -> Option<&SampleCommit> {
        self.commits
            .iter()
            .find(|commit| commit.comparison.id() == id)
    }

    /// The comparison that follows `id` in history order, without wrapping.
    pub fn commit_after(&self, id: &ComparisonId) -> Option<&SampleCommit> {
        self.index_of(id).and_then(|ix| self.commits.get(ix + 1))
    }

    /// The comparison that precedes `id` in history order, without wrapping.
    pub fn commit_before(&self, id: &ComparisonId) -> Option<&SampleCommit> {
        self.index_of(id)
            .and_then(|ix| ix.checked_sub(1).and_then(|ix| self.commits.get(ix)))
    }

    fn index_of(&self, id: &ComparisonId) -> Option<usize> {
        self.commits
            .iter()
            .position(|commit| commit.comparison.id() == id)
    }
}

impl Default for SampleReview {
    fn default() -> Self {
        Self::new()
    }
}

/// Builds a comparison for one sample commit, with both snapshots named.
fn comparison(
    short_id: &str,
    parent_label: &str,
    files: impl IntoIterator<Item = ChangedFile>,
) -> Comparison {
    Comparison::new(
        ComparisonId::new(format!("sample/commit/{short_id}")),
        Snapshot::new(
            SnapshotId::new(format!("sample/commit/{short_id}/parent")),
            parent_label,
        ),
        Snapshot::new(
            SnapshotId::new(format!("sample/commit/{short_id}")),
            short_id,
        ),
        files,
    )
}

/// A file that exists only in the modified snapshot.
fn added(path: &str, content: &str) -> ChangedFile {
    ChangedFile::new(
        FileId::new(path),
        FileSide::Missing,
        FileSide::present(path, Content::text(content)),
    )
}

/// A file that exists only in the original snapshot.
fn deleted(path: &str, content: &str) -> ChangedFile {
    ChangedFile::new(
        FileId::new(path),
        FileSide::present(path, Content::text(content)),
        FileSide::Missing,
    )
}

/// A file that exists in both snapshots at the same path.
fn modified(path: &str, original: &str, modified: &str) -> ChangedFile {
    ChangedFile::new(
        FileId::new(path),
        FileSide::present(path, Content::text(original)),
        FileSide::present(path, Content::text(modified)),
    )
}

/// A structured artifact that exists only in the modified snapshot.
fn added_record(path: &str, bytes: Vec<u8>) -> ChangedFile {
    ChangedFile::new(
        FileId::new(path),
        FileSide::Missing,
        FileSide::present(
            path,
            Content::artifact(REVIEW_RECORD_MEDIA, REVIEW_RECORD_SCHEMA, bytes),
        ),
    )
}

/// A structured artifact that exists in both snapshots at the same path.
fn modified_record(path: &str, original: Vec<u8>, modified: Vec<u8>) -> ChangedFile {
    ChangedFile::new(
        FileId::new(path),
        FileSide::present(
            path,
            Content::artifact(REVIEW_RECORD_MEDIA, REVIEW_RECORD_SCHEMA, original),
        ),
        FileSide::present(
            path,
            Content::artifact(REVIEW_RECORD_MEDIA, REVIEW_RECORD_SCHEMA, modified),
        ),
    )
}

/// The sample's deliberately small custom record format, written literally.
///
/// The bytes are opaque to the host: only the fixture plugin knows that this
/// format is `PRR1`, a version byte, a little-endian field count, and
/// length-prefixed UTF-8 fields. The host never parses or compares them.
fn review_record(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"PRR1");
    bytes.push(1);
    bytes.extend_from_slice(&(fields.len() as u16).to_le_bytes());
    for (key, value) in fields {
        bytes.push(key.len() as u8);
        bytes.extend_from_slice(key.as_bytes());
        bytes.extend_from_slice(&(value.len() as u16).to_le_bytes());
        bytes.extend_from_slice(value.as_bytes());
    }
    bytes
}

const RECORD_V1: &[(&str, &str)] = &[
    ("title", "Proofread review record"),
    ("status", "draft"),
    ("reviewers", "2"),
];

const RECORD_V2: &[(&str, &str)] = &[
    ("title", "Proofread review record"),
    ("status", "review"),
    ("reviewers", "3"),
    ("owner", "grace"),
];

const RECORD_V3: &[(&str, &str)] = &[
    ("title", "Proofread review record"),
    ("status", "approved"),
    ("reviewers", "4"),
    ("owner", "grace"),
    ("note", "bounds confirmed"),
];

const LIB_RS_V1: &str = "//! Proofread's application composition boundary.

use gpui_kit::{App, Application, QuitMode};

pub const APP_NAME: &str = \"Proofread\";

pub fn application() -> Application {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
}

pub fn launch(cx: &mut App) {
    gpui_kit::init(cx);
    open_window(cx).expect(\"failed to open the Proofread window\");
}
";

const LIB_RS_V2: &str = "//! Proofread's application composition boundary.

use gpui_kit::{App, Application, QuitMode, TitlebarOptions, WindowOptions};

pub const APP_NAME: &str = \"Proofread\";

pub fn application() -> Application {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
}

pub fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        app_id: Some(\"dev.proofread.Proofread\".into()),
        ..Default::default()
    }
}

pub fn launch(cx: &mut App) {
    gpui_kit::init(cx);
    open_window(window_options(), cx).expect(\"failed to open the Proofread window\");
}
";

const LIB_RS_V3: &str = "//! Proofread's application composition boundary.

use gpui_kit::{App, Application, QuitMode, Rems, TitlebarOptions, WindowOptions, rems};

pub const APP_NAME: &str = \"Proofread\";

pub const HISTORY_MIN_WIDTH: Rems = rems(15.);
pub const DETAIL_MIN_WIDTH: Rems = rems(22.);

pub fn application() -> Application {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
}

pub fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        app_id: Some(\"dev.proofread.Proofread\".into()),
        ..Default::default()
    }
}

pub fn launch(cx: &mut App) {
    gpui_kit::init(cx);
    open_window(window_options(), cx).expect(\"failed to open the Proofread window\");
}
";

const VIEW_RS_V1: &str = "//! The production Proofread window view.

use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div};

const HISTORY_TITLE: &str = \"History\";
const DETAIL_TITLE: &str = \"Details\";
const DETAIL_EMPTY_TITLE: &str = \"No commit selected\";

pub struct Proofread {
    history_open: bool,
}

impl Proofread {
    fn render_history(&self) -> impl IntoElement {
        div().child(HISTORY_TITLE)
    }

    fn render_detail(&self) -> impl IntoElement {
        div().child(DETAIL_TITLE)
    }
}

impl Render for Proofread {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_history())
            .child(self.render_detail())
    }
}
";

const VIEW_RS_V2: &str = "//! The production Proofread window view.

use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};

use crate::{DETAIL_MIN_WIDTH, HISTORY_MIN_WIDTH};

const HISTORY_TITLE: &str = \"History\";
const DETAIL_TITLE: &str = \"Details\";
const DETAIL_EMPTY_TITLE: &str = \"No commit selected\";

pub struct Proofread {
    split: ResizableState,
    history_open: bool,
}

impl Proofread {
    fn render_history(&self) -> impl IntoElement {
        div().child(HISTORY_TITLE)
    }

    fn render_detail(&self) -> impl IntoElement {
        div().child(DETAIL_TITLE)
    }
}

impl Render for Proofread {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        div().flex().size_full().child(
            h_resizable(\"proofread-split\")
                .with_state(&self.split)
                .child(
                    resizable_panel()
                        .size(HISTORY_MIN_WIDTH.to_pixels(rem))
                        .child(self.render_history()),
                )
                .child(
                    resizable_panel()
                        .size_range(DETAIL_MIN_WIDTH.to_pixels(rem)..gpui_kit::Pixels::MAX)
                        .child(self.render_detail()),
                ),
        )
    }
}
";

const LAYOUT_MD: &str = "# Workspace layout

The workspace is a compact history pane and a detail pane.

- History lists commits and owns its own scrolling.
- Detail receives the surplus width and shows the selected commit.
- The split's divider position is retained while the window is open.
";

const SAMPLE_REVIEW_MD: &str = "# Sample review\n\nThe bundled review is deterministic sample data.\n\n- It is not an opened repository.\n- Selecting a commit shows its metadata and its multi-file comparison.\n";

const SAMPLE_REVIEW_MD_V2: &str = "# Sample review\n\nThe bundled review is deterministic sample data.\n\n- It is not an opened repository.\n- Selecting a commit shows its metadata and its multi-file comparison.\n- Structured fixture artifacts are compared by an approved tool.\n";

fn open_a_native_window() -> SampleCommit {
    SampleCommit {
        metadata: CommitMetadata::new(
            "4f2a1c9",
            "Ada Lovelace",
            "2024-03-04 09:12",
            "Open a native Proofread window",
            "Add the application bootstrap and the first window surface. The window\nopens through GPUI Kit and quits when its last window closes.",
        ),
        comparison: comparison(
            "4f2a1c9",
            "Empty baseline",
            [
                // A root commit is compared against an empty baseline, so both
                // of its files exist only in the modified snapshot.
                added(
                    "Cargo.toml",
                    "[workspace]\nmembers = [\"crates/proofread\", \"crates/proofread-app\"]\nresolver = \"3\"\n",
                ),
                added("crates/proofread/src/lib.rs", LIB_RS_V1),
            ],
        ),
    }
}

fn split_the_workspace() -> SampleCommit {
    SampleCommit {
        metadata: CommitMetadata::new(
            "9b3e0d7",
            "Grace Hopper",
            "2024-03-05 14:40",
            "Split the workspace into history and detail",
            "The workspace reserves a compact history pane and gives the detail pane\nthe surplus width. Both regions own their own overflow.",
        ),
        comparison: comparison(
            "9b3e0d7",
            "Parent of 9b3e0d7",
            [
                modified("crates/proofread/src/lib.rs", LIB_RS_V1, LIB_RS_V2),
                added("crates/proofread/src/view.rs", VIEW_RS_V1),
                added("docs/layout.md", LAYOUT_MD),
            ],
        ),
    }
}

fn derive_pane_minima() -> SampleCommit {
    SampleCommit {
        metadata: CommitMetadata::new(
            "c81f7b2",
            "Barbara Liskov",
            "2024-03-06 11:05",
            "Derive pane minima from the interface scale",
            "Pane minima and the window minimum follow the theme's base font, so a\nzoomed interface keeps both regions readable instead of clipping them.",
        ),
        comparison: comparison(
            "c81f7b2",
            "Parent of c81f7b2",
            [
                modified("crates/proofread/src/lib.rs", LIB_RS_V2, LIB_RS_V3),
                modified("crates/proofread/src/view.rs", VIEW_RS_V1, VIEW_RS_V2),
                deleted("docs/layout.md", LAYOUT_MD),
            ],
        ),
    }
}

fn explain_the_sample() -> SampleCommit {
    SampleCommit {
        metadata: CommitMetadata::new(
            "e57d10a",
            "Margaret Hamilton",
            "2024-03-07 16:28",
            "Explain the built-in sample review",
            "Document that the bundled review is deterministic sample data and never\nan opened repository.",
        ),
        comparison: comparison(
            "e57d10a",
            "Parent of e57d10a",
            [
                added("docs/sample-review.md", SAMPLE_REVIEW_MD),
                modified(
                    "crates/proofread/src/view.rs",
                    VIEW_RS_V2,
                    &format!(
                        "{VIEW_RS_V2}\n/// Shown while the workspace reads a bundled sample review.\npub const SAMPLE_NOTICE: &str = \"Sample data\";\n"
                    ),
                ),
            ],
        ),
    }
}

fn add_the_review_record() -> SampleCommit {
    SampleCommit {
        metadata: CommitMetadata::new(
            "6f1a2b3",
            "Frances Allen",
            "2024-03-08 10:14",
            "Add the review record fixture",
            "Introduce a deliberately small structured review record whose bytes are\nopaque to the host and compared only by a specialized tool.",
        ),
        comparison: comparison(
            "6f1a2b3",
            "Parent of 6f1a2b3",
            [added_record(REVIEW_RECORD_PATH, review_record(RECORD_V1))],
        ),
    }
}

fn update_the_review_record() -> SampleCommit {
    SampleCommit {
        metadata: CommitMetadata::new(
            "7a2b3c4",
            "Frances Allen",
            "2024-03-09 09:30",
            "Update the review record",
            "Move the record status forward and add its owner, beside an ordinary\ntext change in the same commit.",
        ),
        comparison: comparison(
            "7a2b3c4",
            "Parent of 7a2b3c4",
            [
                modified(
                    "docs/sample-review.md",
                    SAMPLE_REVIEW_MD,
                    SAMPLE_REVIEW_MD_V2,
                ),
                modified_record(
                    REVIEW_RECORD_PATH,
                    review_record(RECORD_V1),
                    review_record(RECORD_V2),
                ),
            ],
        ),
    }
}

fn revise_the_review_record() -> SampleCommit {
    SampleCommit {
        metadata: CommitMetadata::new(
            "8b3c4d5",
            "Frances Allen",
            "2024-03-10 15:02",
            "Revise the review record",
            "Record the approval and the bounds check in the structured review\nrecord. This comparison carries only the artifact.",
        ),
        comparison: comparison(
            "8b3c4d5",
            "Parent of 8b3c4d5",
            [modified_record(
                REVIEW_RECORD_PATH,
                review_record(RECORD_V2),
                review_record(RECORD_V3),
            )],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_catalog_is_deterministic_and_explicit() {
        let first = SampleReview::new();
        let second = SampleReview::new();
        assert_eq!(first, second, "the sample has no clock or filesystem input");
        assert_eq!(first.source().provenance(), SourceProvenance::Sample);
        assert_eq!(first.source().title(), SAMPLE_SOURCE_TITLE);

        let files: Vec<_> = first
            .commits()
            .iter()
            .flat_map(|commit| commit.comparison().files())
            .collect();
        assert!(
            files.iter().any(|file| file.original().is_missing()),
            "an added file states its missing original side"
        );
        assert!(
            files.iter().any(|file| file.modified().is_missing()),
            "a deleted file states its missing modified side"
        );
        for commit in first.commits() {
            assert!(!commit.comparison().original().label().is_empty());
            assert!(!commit.comparison().modified().label().is_empty());
        }

        // The first comparison names an empty baseline, so nothing about it
        // may claim a reviewable original side.
        let root = first.commits()[0].comparison();
        assert_eq!(root.original().label(), "Empty baseline");
        assert!(
            root.files().iter().all(|file| file.original().is_missing()),
            "a root comparison against an empty baseline has only added files"
        );
    }
}
