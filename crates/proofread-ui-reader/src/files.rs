//! The changed-file list: what each file's change is, in words, and the rows
//! that carry it.
//!
//! A branch review is read file by file, so the list is the navigator. Every
//! row says honestly what kind of change its file is — added, deleted,
//! modified, renamed (with the path it came from), rename-only, mode-only,
//! binary, too large — in text and a glyph, never in colour alone. A file the
//! built-in text comparison cannot show says so on its row, so an unavailable
//! text diff never looks like an unchanged or empty file.
//!
//! The descriptions are derived from the comparison model's own
//! [`ChangedFile`], not from any Git or forge type, so one list serves a local
//! branch and a pull request alike.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::{
    AnyElement, App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    div, prelude::FluentBuilder as _, rems,
};
use proofread_comparison::{ChangedFile, Content, FileId, FileSide, FileStatus};

use crate::coverage::FileMark;
use crate::identity;

/// The height one file row occupies, in rems.
///
/// The virtualized list is told this height for every row, and the row is
/// given the same definite height, so measured and declared geometry cannot
/// drift apart at any zoom.
pub(crate) const ROW_HEIGHT_REMS: f32 = 2.75;

/// The height of a row with nothing to say beyond its name, in rems.
pub(crate) const ROW_PLAIN_HEIGHT_REMS: f32 = 1.75;

/// The height of a directory's heading, in rems.
pub(crate) const GROUP_HEIGHT_REMS: f32 = 1.75;

/// The media type a repository source declares for a submodule pointer.
const SUBMODULE_MEDIA: &str = "application/vnd.git.submodule";

/// Why a side of a file has no text to compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opaque {
    /// Non-text bytes the source carried.
    Binary,
    /// A side the source did not load because it is over the reader's bound.
    TooLarge,
    /// A submodule pointer: it names a commit of another repository.
    Submodule,
    /// A side the source could not load or size.
    NotLoaded,
    /// A side the source reads when the file is opened.
    ReadWhenOpened,
}

impl Opaque {
    /// What the file is, as a phrase inside a sentence.
    fn phrase(self) -> &'static str {
        match self {
            Self::Binary => "binary file",
            Self::TooLarge => "too large to load",
            Self::Submodule => "submodule",
            Self::NotLoaded => "not loaded",
            Self::ReadWhenOpened => "read when opened",
        }
    }
}

/// One side's text availability.
fn opaque_side(side: &FileSide) -> Option<Opaque> {
    let content = side.version()?.content();
    match content {
        Content::Text(_) => None,
        Content::Artifact(_) => Some(Opaque::Binary),
        Content::Unloaded(unloaded) => Some(if unloaded.media_type() == SUBMODULE_MEDIA {
            Opaque::Submodule
        } else if unloaded.later().is_some() {
            Opaque::ReadWhenOpened
        } else if unloaded.size().is_some() {
            Opaque::TooLarge
        } else {
            Opaque::NotLoaded
        }),
    }
}

/// What one file's change is, said once for every place that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileChange {
    glyph: &'static str,
    /// Whether the diff's own file header says all there is to say: a text
    /// file added, deleted or modified. Anything else — a rename, a mode change,
    /// a file with no text — is something an empty-looking diff could hide.
    plain: bool,
    /// The kind of change in words: `Renamed from a.rs, no content change`.
    kind: String,
    /// The kind of change in few words, for a list row that cannot hold the
    /// full sentence: the rest is in the row's tooltip and accessible name.
    brief: String,
    /// What a diff's own file header cannot say about a change with no text, in
    /// a few words: a mode change's meaning. Absent for the rest.
    header_note: Option<String>,
    /// Why there is no text diff, when there is none to show.
    reason: Option<String>,
}

impl FileChange {
    /// Describes one changed file.
    ///
    /// `no_text_diff` says whether the comparison tool in use presents no text
    /// diff for the file; the content facts (binary, too large) are the file's
    /// own, but "no text diff" is only true of the tool that cannot show it.
    pub(crate) fn describe(file: &ChangedFile, no_text_diff: bool) -> Self {
        let opaque = opaque_side(file.modified()).or_else(|| opaque_side(file.original()));
        let unchanged = file.content_is_unchanged();
        let old_path = match (file.original().version(), file.modified().version()) {
            (Some(original), Some(modified)) if original.path() != modified.path() => {
                Some(original.path())
            }
            _ => None,
        };
        let mut brief = None;
        let mut header_note = None;
        let (glyph, mut kind) = match file.status() {
            FileStatus::Added => ("A", "Added".to_owned()),
            FileStatus::Deleted => ("D", "Deleted".to_owned()),
            FileStatus::Modified => ("M", "Modified".to_owned()),
            FileStatus::Renamed => {
                let from = old_path.unwrap_or_default();
                let what = if unchanged {
                    ", no content change"
                } else if opaque.is_none() {
                    ", content edited"
                } else {
                    ""
                };
                brief = Some(format!("Renamed{what}"));
                // A rename with nothing else changed has no line to read: its
                // block leads with the word, not with "+0 −0".
                if unchanged {
                    header_note = brief.clone();
                }
                ("R", format!("Renamed from {from}{what}"))
            }
            FileStatus::ModeChanged => {
                let mode = |side: &FileSide| {
                    side.version()
                        .and_then(|version| version.mode())
                        .unwrap_or("unknown")
                        .to_owned()
                };
                let (from, to) = (mode(file.original()), mode(file.modified()));
                let meaning = match (is_executable(&from), is_executable(&to)) {
                    (Some(false), Some(true)) => Some("now executable"),
                    (Some(true), Some(false)) => Some("no longer executable"),
                    _ => None,
                };
                if let Some(meaning) = meaning {
                    let mut capital = meaning.to_owned();
                    capital[..1].make_ascii_uppercase();
                    brief = Some(capital.clone());
                    header_note = Some(format!("{capital} (mode {from} → {to})"));
                }
                let said = meaning.map_or_else(String::new, |meaning| format!(" ({meaning})"));
                (
                    "±",
                    format!("Mode changed {from} → {to}{said}, content unchanged"),
                )
            }
            // A status this reader does not know is still a change.
            _ => ("?", "Changed".to_owned()),
        };
        if let Some(opaque) = opaque {
            kind.push_str(", ");
            kind.push_str(opaque.phrase());
        }
        if no_text_diff {
            kind.push_str(", no text diff");
        }
        let brief = brief.unwrap_or_else(|| kind.clone());
        let reason = no_text_diff.then(|| reason(file, opaque));
        let plain = opaque.is_none()
            && matches!(
                file.status(),
                FileStatus::Added | FileStatus::Deleted | FileStatus::Modified
            );
        Self {
            glyph,
            plain,
            kind,
            brief,
            header_note,
            reason,
        }
    }

    /// The kind of change in few words, for a row that cannot hold the sentence.
    pub(crate) fn brief(&self) -> &str {
        &self.brief
    }

    /// What the diff's file header adds about a change with no text, if
    /// anything.
    pub(crate) fn header_note(&self) -> Option<&str> {
        self.header_note.as_deref()
    }

    /// The one-letter or one-symbol mark of the change kind.
    #[cfg(test)]
    pub(crate) fn glyph(&self) -> &'static str {
        self.glyph
    }

    /// Whether the change is an ordinary text edit the diff speaks for itself
    /// about.
    pub(crate) fn is_plain(&self) -> bool {
        self.plain
    }

    /// The kind of change in words.
    #[cfg(test)]
    pub(crate) fn kind(&self) -> &str {
        &self.kind
    }

    /// Why the file has no text diff, when it has none.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}

/// The sentence the detail area gives for a file with no text diff.
fn reason(file: &ChangedFile, opaque: Option<Opaque>) -> String {
    let why = match opaque {
        Some(Opaque::Binary) => "This is a binary file",
        Some(Opaque::TooLarge) => "This file is too large to load",
        Some(Opaque::Submodule) => "This is a submodule pointer",
        Some(Opaque::NotLoaded) => "This file's content could not be loaded",
        Some(Opaque::ReadWhenOpened) => "This file's content is read when you open it",
        None => "This file cannot be shown as text here",
    };
    format!(
        "{why}, so there is no text diff to show. The file did change: original {}, modified {}.",
        describe_side(file.original()),
        describe_side(file.modified())
    )
}

/// Whether a Git file mode (`100755`) has an executable bit, when it is a mode.
fn is_executable(mode: &str) -> Option<bool> {
    u32::from_str_radix(mode, 8)
        .ok()
        .map(|mode| mode & 0o111 != 0)
}

/// One side in a few words: absent, or what it holds, with its media type, its
/// schema where that says something a reader can use, and how big it is.
fn describe_side(side: &FileSide) -> String {
    let Some(version) = side.version() else {
        return "absent".to_owned();
    };
    match version.content() {
        Content::Text(text) => format!("{} bytes of text", text.len()),
        Content::Artifact(artifact) => kind_and_size(
            artifact.media_type(),
            artifact.schema(),
            Some(artifact.len() as u64),
        ),
        Content::Unloaded(unloaded) if unloaded.later().is_some() => {
            format!("{}, read when the file is opened", unloaded.media_type())
        }
        Content::Unloaded(unloaded) => format!(
            "{}, content not loaded",
            kind_and_size(unloaded.media_type(), unloaded.schema(), unloaded.size())
        ),
    }
}

/// A media type and size, with the storage schema only where it says something
/// a reader can use: Git's own blob schema is bookkeeping.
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

/// One row of the file list: a file by its identity, path and change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    id: FileId,
    path: String,
    old_path: Option<String>,
    change: FileChange,
}

impl FileEntry {
    /// A row for a file the comparison model describes.
    pub fn of(file: &ChangedFile, no_text_diff: bool) -> Self {
        let old_path = match (file.original().version(), file.modified().version()) {
            (Some(original), Some(modified)) if original.path() != modified.path() => {
                Some(original.path().to_owned())
            }
            _ => None,
        };
        Self {
            id: file.id().clone(),
            path: file.path().to_owned(),
            old_path,
            change: FileChange::describe(file, no_text_diff),
        }
    }

    /// A row for a file only the comparison tool knows: a path, and no claim
    /// about what kind of change it is.
    pub(crate) fn path_only(id: FileId, path: String) -> Self {
        Self {
            id,
            path,
            old_path: None,
            change: FileChange {
                glyph: "?",
                plain: true,
                kind: "Changed".to_owned(),
                brief: "Changed".to_owned(),
                header_note: None,
                reason: None,
            },
        }
    }

    pub fn id(&self) -> &FileId {
        &self.id
    }

    /// The path the file has now.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The path the file had before, when it was renamed.
    pub fn old_path(&self) -> Option<&str> {
        self.old_path.as_deref()
    }

    pub(crate) fn change(&self) -> &FileChange {
        &self.change
    }

    /// What hovering the row says: the whole path, and the whole change, which
    /// the row itself may have to shorten.
    pub(crate) fn tooltip(&self) -> String {
        format!("{}\n{}", self.path, self.change.kind)
    }

    /// The row's accessible name: what changed, then where.
    pub fn label(&self) -> String {
        format!("{}: {}", self.change.kind, self.path)
    }

    /// Whether the file's name matches what the reviewer typed in the name
    /// filter: the path it has, or the path a rename came from. `query` is
    /// lower case; nothing typed matches every file.
    pub fn matches_name(&self, query: &str) -> bool {
        query.is_empty()
            || self.path.to_lowercase().contains(query)
            || self
                .old_path
                .as_deref()
                .is_some_and(|old| old.to_lowercase().contains(query))
    }

    /// What a search over files matches: the path, the path a rename came from,
    /// and the words of the kind of change.
    pub fn search_text(&self) -> String {
        format!(
            "{} {} {}",
            self.path,
            self.old_path.as_deref().unwrap_or_default(),
            self.change.kind
        )
    }

    /// Where the file is: its directory, empty for a file at the root.
    pub fn directory(&self) -> &str {
        self.path
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory)
    }

    /// The file's own name.
    fn name(&self) -> &str {
        self.path
            .rsplit_once('/')
            .map_or(&self.path, |(_, name)| name)
    }
}

/// The order a file tree lists two paths in: folder by folder, a folder's
/// subfolders before its own files, names compared as text.
///
/// Sorting by the whole path as text would put `src/forge.rs` between
/// `src/forge/a.rs` and `src/forge_surface.rs`, splitting `src` in two.
pub fn tree_order(a: &str, b: &str) -> std::cmp::Ordering {
    let mut left = a.split('/').peekable();
    let mut right = b.split('/').peekable();
    loop {
        match (left.next(), right.next()) {
            (Some(l), Some(r)) => {
                // A component followed by more is a folder; the last is a file.
                let l_folder = left.peek().is_some();
                let r_folder = right.peek().is_some();
                if l_folder != r_folder {
                    return r_folder.cmp(&l_folder);
                }
                match l.cmp(r) {
                    std::cmp::Ordering::Equal => {}
                    other => return other,
                }
            }
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
        }
    }
}

/// What a row says besides its file's change.
pub struct RowState<'a> {
    /// How many private findings are about the file, sent or not.
    pub findings: usize,
    /// How many of those the forge already has.
    pub sent: usize,
    /// How many forge threads are shown on the file.
    pub threads: usize,
    /// The title of the provider those threads come from.
    pub provider: &'a str,
    /// Its coverage, while coverage is shown.
    pub mark: Option<&'a FileMark>,
    /// Whether its change differs from before the last review update.
    pub updated: bool,
    /// Whether it is the file on show.
    pub selected: bool,
    /// Whether the list holds the keyboard.
    pub keyboard: bool,
}

/// A request from a row to select one file.
pub type SelectHandler = Rc<dyn Fn(&FileId, &mut Window, &mut App)>;

/// The count of private findings, in words: `1 finding`.
fn findings_words(count: usize) -> String {
    match count {
        1 => "1 finding".to_owned(),
        count => format!("{count} findings"),
    }
}

/// The count of forge threads, in words: `2 threads`.
fn threads_words(count: usize) -> String {
    match count {
        1 => "1 thread".to_owned(),
        count => format!("{count} threads"),
    }
}

impl RowState<'_> {
    /// What the row's second line says: the kind of change when the glyph does
    /// not say it all, the findings and threads of the file as labelled counts,
    /// and whose mark covers it when a plugin or the automatic rule made it.
    /// Nothing at all when there is nothing to say, so the row stays one line.
    pub fn note(&self, entry: &FileEntry) -> Option<String> {
        let mut parts = Vec::new();
        if !entry.change.is_plain() {
            parts.push(entry.change.brief().to_owned());
        }
        let unsent = self.findings.saturating_sub(self.sent);
        if unsent > 0 {
            parts.push(findings_words(unsent));
        }
        if self.sent > 0 {
            parts.push(format!("{} sent", self.sent));
        }
        if self.threads > 0 {
            parts.push(threads_words(self.threads));
        }
        match self.mark {
            Some(FileMark::Reviewed {
                plugin: Some(title),
                ..
            }) => parts.push(format!("by {title}")),
            Some(FileMark::Reviewed {
                automatic: true, ..
            }) => parts.push("automatically".to_owned()),
            _ => {}
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// One file row.
///
/// The first line is the file's own name, and the second, when there is
/// anything to say, says in words what kind of change it is when the letter
/// does not, how many findings and threads the file has, and whose mark covers
/// it. The directory is the heading above the row. The full path, and the path a
/// rename came from, stay reachable in the tooltip and the accessible name. The
/// trailing lane is reserved: a coverage mark belongs there, so it can appear
/// without moving the name.
pub fn file_row(
    entry: &FileEntry,
    state: RowState<'_>,
    on_select: SelectHandler,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let note = state.note(entry);
    let RowState {
        findings,
        threads,
        provider,
        mark,
        updated,
        selected,
        keyboard,
        ..
    } = state;
    let theme = cx.theme();
    let row_height = row_height(window, note.is_some());
    let id = entry.id.clone();
    let mut tooltip = entry.tooltip();
    let coverage = mark.map(coverage_lane);
    if let Some(lane) = &coverage {
        tooltip.push('\n');
        tooltip.push_str(&lane.name);
    }
    div()
        .id(identity::file_row(&entry.id))
        .role(Role::ListItem)
        .test_support()
        .aria_label({
            let mut label = entry.label();
            if findings > 0 {
                label = format!("{label}, {}", findings_words(findings));
            }
            if threads > 0 {
                label = format!(
                    "{label}, {}",
                    proofread_ui_discussion::discussion::count_phrase(threads, provider)
                );
            }
            if updated {
                label = format!("{label}, changed since your last read");
            }
            match mark {
                Some(FileMark::Earlier { why, .. }) => {
                    format!("{label}, needs another look: {}", why.phrase())
                }
                Some(FileMark::Reviewed {
                    plugin: Some(title),
                    ..
                }) => format!("{label}, reviewed by the plugin {title}"),
                Some(FileMark::Reviewed {
                    automatic: true, ..
                }) => format!("{label}, reviewed automatically"),
                Some(FileMark::Reviewed { .. }) => format!("{label}, reviewed"),
                _ => label,
            }
        })
        .aria_selected(selected)
        .relative()
        .flex_shrink_0()
        // The list gives a row the width of its viewport only if the row asks
        // for it: otherwise a long path is measured at its natural width and the
        // row grows past the list instead of shortening the path.
        .w_full()
        .h(row_height)
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .when(selected, |this| {
            this.bg(theme.list_active).text_color(theme.foreground)
        })
        .when(!selected, |this| {
            this.hover(|style| style.bg(theme.list_hover))
                .text_color(theme.foreground)
        })
        // The selected row is the one the keys act on only while the list has
        // the keyboard, and then it says so with a one-pixel inset in the focus
        // role and a bolder name; otherwise it is only the file on show. The
        // inset is reserved on every row, so taking the keys moves nothing.
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .when(selected && keyboard, |this| {
            this.font_semibold().border_color(theme.ring)
        })
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
        })
        .child(
            div()
                .flex_shrink_0()
                .w(rems(1.))
                .text_center()
                .text_size(proofread_theme::SMALL)
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child(entry.change.glyph),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "proofread-file-name/{}",
                            entry.id.as_str()
                        )))
                        .test_support()
                        .aria_label(entry.name().to_owned())
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis_middle()
                        .text_size(proofread_theme::SMALL)
                        .child(entry.name().to_owned()),
                )
                .when_some(note, |this, note| {
                    this.child(
                        div()
                            .id(SharedString::from(format!(
                                "proofread-file-note/{}",
                                entry.id.as_str()
                            )))
                            // The extra-small gap between the two lines.
                            .mt(rems(2. / 12.))
                            .role(Role::Label)
                            .test_support()
                            .aria_label(note.clone())
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(note),
                    )
                }),
        )
        .when(updated, |this| {
            // A file the reviewer had covered says so in the same chip, so one
            // row reads as one statement rather than two.
            let (text, name) = match mark {
                Some(FileMark::Earlier { why, .. }) => (
                    "Needs another look",
                    format!(
                        "Changed since your last read; you had reviewed it and it needs another \
                         look: {}",
                        why.phrase()
                    ),
                ),
                _ => (
                    "Changed in the last update",
                    "Changed since your last read".to_owned(),
                ),
            };
            this.child(
                div()
                    .id(SharedString::from(format!(
                        "proofread-file-updated/{}",
                        entry.id.as_str()
                    )))
                    .role(Role::Label)
                    .test_support()
                    .aria_label(name)
                    .flex_shrink_0()
                    .text_size(proofread_theme::SMALL)
                    // Only what needs another look is drawn in the attention
                    // colour; a plain change is neutral.
                    .text_color(if matches!(mark, Some(FileMark::Earlier { .. })) {
                        theme.primary
                    } else {
                        theme.muted_foreground
                    })
                    .child(text),
            )
        })
        .when(
            !updated && matches!(mark, Some(FileMark::Earlier { .. })),
            |this| {
                let why = match mark {
                    Some(FileMark::Earlier { why, .. }) => why.phrase(),
                    _ => "",
                };
                this.child(
                    div()
                        .id(SharedString::from(format!(
                            "proofread-file-attention/{}",
                            entry.id.as_str()
                        )))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(format!(
                            "You had reviewed it and it needs another look: {why}"
                        ))
                        .flex_shrink_0()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.primary)
                        .child("Needs another look"),
                )
            },
        )
        .child(coverage_cell(&entry.id, coverage, theme))
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx);
        })
        .into_any_element()
}

/// The heading above the files of one directory.
pub fn group_heading(first: &FileId, directory: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let name = if directory.is_empty() {
        "Repository root".to_owned()
    } else {
        directory.to_owned()
    };
    div()
        .id(SharedString::from(format!(
            "proofread-file-group/{}",
            first.as_str()
        )))
        .role(Role::Heading)
        .test_support()
        .aria_label(name.clone())
        .flex_shrink_0()
        .w_full()
        .h(rems(GROUP_HEIGHT_REMS))
        .flex()
        .items_end()
        .px_3()
        .pb_0p5()
        .min_w_0()
        .text_size(proofread_theme::SMALL)
        .font_medium()
        .text_color(theme.muted_foreground)
        .child(
            div()
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis_middle()
                .child(name),
        )
        .into_any_element()
}

/// What a row's coverage lane shows: a symbol, so the state is never colour
/// alone, and its name in words.
struct Lane {
    icon: Option<IconName>,
    name: String,
    reviewed: bool,
}

fn coverage_lane(mark: &FileMark) -> Lane {
    match mark {
        // Nothing to draw for a file no mark covers: the lane stays empty so
        // names line up, and its name says "Not reviewed".
        FileMark::Unreviewed => Lane {
            icon: None,
            name: mark.describe(),
            reviewed: false,
        },
        FileMark::Reviewed {
            plugin: Some(_), ..
        } => Lane {
            // A named plugin's mark: neither the reviewer's tick nor the
            // automatic rule's, so it has a symbol of its own, and its name in
            // words.
            icon: Some(IconName::Diamond),
            name: mark.describe(),
            reviewed: true,
        },
        FileMark::Reviewed {
            automatic: true, ..
        } => Lane {
            // Not the reviewer's tick: an automatic mark is never read as a
            // personal inspection.
            icon: Some(IconName::CircleDot),
            name: mark.describe(),
            reviewed: true,
        },
        FileMark::Reviewed { .. } => Lane {
            icon: Some(IconName::CircleCheck),
            name: mark.describe(),
            reviewed: true,
        },
        FileMark::Earlier { .. } => Lane {
            icon: Some(IconName::CircleAlert),
            name: mark.describe(),
            reviewed: false,
        },
    }
}

/// The trailing lane: empty while coverage is off, so the name never moves.
fn coverage_cell(
    id: &FileId,
    lane: Option<Lane>,
    theme: &gpui_kit::component::Theme,
) -> AnyElement {
    let cell = div()
        .flex_shrink_0()
        .w(rems(1.))
        .h(rems(1.))
        .text_center()
        .text_size(proofread_theme::SMALL);
    match lane {
        None => cell.into_any_element(),
        Some(lane) => cell
            .id(SharedString::from(format!(
                "proofread-file-coverage/{}",
                id.as_str()
            )))
            .role(Role::Label)
            .test_support()
            .aria_label(lane.name)
            // A mark is quiet; a file that needs another look is not.
            .text_color(if lane.reviewed {
                theme.muted_foreground
            } else {
                theme.foreground
            })
            .when_some(lane.icon, |this, icon| {
                this.child(Icon::new(icon).size_3p5())
            })
            .into_any_element(),
    }
}

/// The pixel height a file row occupies at the window's current zoom: one line
/// for a row with nothing more to say, two for one with a second line.
pub fn row_height(window: &Window, with_note: bool) -> Pixels {
    window.rem_size()
        * if with_note {
            ROW_HEIGHT_REMS
        } else {
            ROW_PLAIN_HEIGHT_REMS
        }
}

/// The pixel height of a directory heading.
pub fn group_height(window: &Window) -> Pixels {
    window.rem_size() * GROUP_HEIGHT_REMS
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::SideFacts;

    fn side(path: &str, content: Content, identity: &str, mode: &str) -> FileSide {
        FileSide::present_with(
            path,
            content,
            SideFacts::new().with_identity(identity).with_mode(mode),
        )
    }

    fn file(original: FileSide, modified: FileSide) -> ChangedFile {
        ChangedFile::new(FileId::new("file"), original, modified)
    }

    #[test]
    fn a_rename_without_edits_is_not_an_empty_diff() {
        let change = FileChange::describe(
            &file(
                side("old.rs", Content::text("same\n"), "blob", "100644"),
                side("new/name.rs", Content::text("same\n"), "blob", "100644"),
            ),
            false,
        );
        assert_eq!(change.kind(), "Renamed from old.rs, no content change");
        assert_eq!(change.glyph(), "R");
        assert_eq!(change.reason(), None);
    }

    #[test]
    fn a_rename_with_edits_says_so() {
        let change = FileChange::describe(
            &file(
                side("old.rs", Content::text("a\n"), "one", "100644"),
                side("new.rs", Content::text("b\n"), "two", "100644"),
            ),
            false,
        );
        assert_eq!(change.kind(), "Renamed from old.rs, content edited");
    }

    #[test]
    fn a_mode_only_change_names_both_modes() {
        let change = FileChange::describe(
            &file(
                side("run.sh", Content::text("x\n"), "blob", "100644"),
                side("run.sh", Content::text("x\n"), "blob", "100755"),
            ),
            false,
        );
        assert_eq!(
            change.kind(),
            "Mode changed 100644 → 100755 (now executable), content unchanged"
        );
    }

    #[test]
    fn a_mode_change_says_when_a_file_became_or_stopped_being_executable() {
        let change = |from: &str, to: &str| {
            FileChange::describe(
                &file(
                    side("run.sh", Content::text("x\n"), "blob", from),
                    side("run.sh", Content::text("x\n"), "blob", to),
                ),
                false,
            )
        };
        let on = change("100644", "100755");
        assert_eq!(
            on.kind(),
            "Mode changed 100644 → 100755 (now executable), content unchanged"
        );
        assert_eq!(on.brief(), "Now executable");
        assert_eq!(
            on.header_note(),
            Some("Now executable (mode 100644 → 100755)")
        );
        let off = change("100755", "100644");
        assert_eq!(off.brief(), "No longer executable");
        assert!(off.kind().contains("(no longer executable)"));
        assert_eq!(change("100644", "100644").header_note(), None);
    }

    #[test]
    fn a_rename_row_stays_short_and_its_tooltip_says_everything() {
        let entry = FileEntry::of(
            &file(
                side("docs/guide.md", Content::text("same\n"), "blob", "100644"),
                side(
                    "docs/handbook.md",
                    Content::text("same\n"),
                    "blob",
                    "100644",
                ),
            ),
            false,
        );
        assert_eq!(entry.change().brief(), "Renamed, no content change");
        assert_eq!(
            entry.tooltip(),
            "docs/handbook.md\nRenamed from docs/guide.md, no content change"
        );
    }

    #[test]
    fn content_that_cannot_be_read_as_text_is_never_described_as_empty() {
        let binary = FileChange::describe(
            &file(
                side(
                    "a.bin",
                    Content::artifact("application/octet-stream", "git/blob", vec![0, 1]),
                    "one",
                    "100644",
                ),
                side(
                    "a.bin",
                    Content::artifact("application/octet-stream", "git/blob", vec![0, 2]),
                    "two",
                    "100644",
                ),
            ),
            true,
        );
        assert_eq!(binary.kind(), "Modified, binary file, no text diff");
        let reason = binary.reason().expect("a reason");
        assert!(reason.contains("binary file") && reason.contains("did change"));

        let large = FileChange::describe(
            &file(
                FileSide::Missing,
                side(
                    "big.txt",
                    Content::unloaded("application/octet-stream", "git/blob", 900_000),
                    "one",
                    "100644",
                ),
            ),
            true,
        );
        assert_eq!(large.kind(), "Added, too large to load, no text diff");
        assert!(large.reason().expect("a reason").contains("900000 bytes"));

        let submodule = FileChange::describe(
            &file(
                FileSide::Missing,
                side(
                    "vendor/lib",
                    Content::unloaded_unknown_size(SUBMODULE_MEDIA, "git/submodule"),
                    "one",
                    "160000",
                ),
            ),
            true,
        );
        assert_eq!(submodule.kind(), "Added, submodule, no text diff");
    }

    #[test]
    fn a_tool_that_presents_the_file_leaves_the_no_text_diff_claim_out() {
        let change = FileChange::describe(
            &file(
                side(
                    "a.bin",
                    Content::artifact("application/x-record", "record", vec![0]),
                    "one",
                    "100644",
                ),
                side(
                    "a.bin",
                    Content::artifact("application/x-record", "record", vec![1]),
                    "two",
                    "100644",
                ),
            ),
            false,
        );
        assert_eq!(change.kind(), "Modified, binary file");
        assert_eq!(change.reason(), None);
    }

    #[test]
    fn the_tree_order_keeps_a_folder_together_and_lists_subfolders_first() {
        let mut paths = vec![
            "README.md",
            "crates/x/src/forge_surface.rs",
            "crates/x/src/forge.rs",
            "crates/x/src/forge/branch_pull.rs",
            "Cargo.toml",
            "crates/x/src/forge/discussion.rs",
            "crates/x/Cargo.toml",
            "crates/a/src/lib.rs",
        ];
        paths.sort_by(|a, b| tree_order(a, b));
        assert_eq!(
            paths,
            [
                "crates/a/src/lib.rs",
                "crates/x/src/forge/branch_pull.rs",
                "crates/x/src/forge/discussion.rs",
                "crates/x/src/forge.rs",
                "crates/x/src/forge_surface.rs",
                "crates/x/Cargo.toml",
                "Cargo.toml",
                "README.md",
            ]
        );
    }

    #[test]
    fn a_path_is_split_into_its_name_and_directory() {
        let entry = FileEntry::of(
            &file(
                FileSide::Missing,
                side("a/b/c.rs", Content::text("x"), "one", "100644"),
            ),
            false,
        );
        assert_eq!(entry.name(), "c.rs");
        assert_eq!(entry.directory(), "a/b");
        let root = FileEntry::of(
            &file(
                FileSide::Missing,
                side("c.rs", Content::text("x"), "one", "100644"),
            ),
            false,
        );
        assert_eq!(root.name(), "c.rs");
        assert_eq!(root.directory(), "");
    }
}
