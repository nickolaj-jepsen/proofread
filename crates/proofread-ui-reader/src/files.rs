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

/// The virtualized list is told this height for every row, and the row is
/// given the same definite height, so measured and declared geometry cannot
/// drift apart at any zoom.
pub(crate) const ROW_HEIGHT_REMS: f32 = proofread_theme::at_base(27.).0;
const INDENT: f32 = proofread_theme::at_base(8.).0;

const SUBMODULE_MEDIA: &str = "application/vnd.git.submodule";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opaque {
    Binary,
    TooLarge,
    Submodule,
    NotLoaded,
    ReadWhenOpened,
}

impl Opaque {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileChange {
    glyph: &'static str,
    plain: bool,
    kind: String,
    brief: String,
    header_note: Option<String>,
    reason: Option<String>,
}

impl FileChange {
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

    pub(crate) fn brief(&self) -> &str {
        &self.brief
    }

    pub(crate) fn header_note(&self) -> Option<&str> {
        self.header_note.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn glyph(&self) -> &'static str {
        self.glyph
    }

    pub(crate) fn is_plain(&self) -> bool {
        self.plain
    }

    #[cfg(test)]
    pub(crate) fn kind(&self) -> &str {
        &self.kind
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}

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

fn is_executable(mode: &str) -> Option<bool> {
    u32::from_str_radix(mode, 8)
        .ok()
        .map(|mode| mode & 0o111 != 0)
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    id: FileId,
    path: String,
    old_path: Option<String>,
    change: FileChange,
    added: usize,
    removed: usize,
}

impl FileEntry {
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
            added: 0,
            removed: 0,
        }
    }

    pub(crate) fn with_lines(mut self, added: usize, removed: usize) -> Self {
        self.added = added;
        self.removed = removed;
        self
    }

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
            added: 0,
            removed: 0,
        }
    }

    pub fn id(&self) -> &FileId {
        &self.id
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn old_path(&self) -> Option<&str> {
        self.old_path.as_deref()
    }

    pub(crate) fn change(&self) -> &FileChange {
        &self.change
    }

    pub(crate) fn tooltip(&self) -> String {
        format!("{}\n{}", self.path, self.change.kind)
    }

    pub fn label(&self) -> String {
        format!("{}: {}", self.change.kind, self.path)
    }

    /// `query` is lower case.
    pub fn matches_name(&self, query: &str) -> bool {
        query.is_empty()
            || self.path.to_lowercase().contains(query)
            || self
                .old_path
                .as_deref()
                .is_some_and(|old| old.to_lowercase().contains(query))
    }

    pub fn search_text(&self) -> String {
        format!(
            "{} {} {}",
            self.path,
            self.old_path.as_deref().unwrap_or_default(),
            self.change.kind
        )
    }

    pub fn directory(&self) -> &str {
        self.path
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory)
    }

    fn name(&self) -> &str {
        self.path
            .rsplit_once('/')
            .map_or(&self.path, |(_, name)| name)
    }
}

/// Sorting by the whole path as text would put `src/forge.rs` between
/// `src/forge/a.rs` and `src/forge_surface.rs`, splitting `src` in two.
pub fn tree_order(a: &str, b: &str) -> std::cmp::Ordering {
    let mut left = a.split('/').peekable();
    let mut right = b.split('/').peekable();
    loop {
        match (left.next(), right.next()) {
            (Some(l), Some(r)) => {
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

pub struct RowState<'a> {
    pub findings: usize,
    pub sent: usize,
    pub threads: usize,
    pub provider: &'a str,
    pub mark: Option<&'a FileMark>,
    pub updated: bool,
    pub selected: bool,
    pub keyboard: bool,
    pub depth: usize,
    pub on_mark: Option<MarkHandler>,
}

pub type SelectHandler = Rc<dyn Fn(&FileId, &mut Window, &mut App)>;

fn findings_words(count: usize) -> String {
    match count {
        1 => "1 finding".to_owned(),
        count => format!("{count} findings"),
    }
}

fn threads_words(count: usize) -> String {
    match count {
        1 => "1 thread".to_owned(),
        count => format!("{count} threads"),
    }
}

impl RowState<'_> {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRow {
    Folder {
        path: String,
        name: String,
        depth: usize,
        files: Vec<usize>,
        open: bool,
    },
    File {
        index: usize,
        depth: usize,
    },
}

#[derive(Default)]
struct Folder<'a> {
    name: &'a str,
    folders: Vec<Folder<'a>>,
    files: Vec<usize>,
}

impl<'a> Folder<'a> {
    fn every_file(&self, into: &mut Vec<usize>) {
        for folder in &self.folders {
            folder.every_file(into);
        }
        into.extend(&self.files);
    }
}

/// The rows of the file tree for files given in [`tree_order`], each with its
/// position among the review's files.
pub fn tree_rows<'a>(
    files: impl IntoIterator<Item = (usize, &'a str)>,
    closed: &std::collections::HashSet<String>,
    keep_open: Option<usize>,
) -> Vec<TreeRow> {
    let mut root = Folder::default();
    for (index, path) in files {
        let mut parts: Vec<&str> = path.split('/').collect();
        parts.pop();
        let mut at = &mut root;
        for part in parts {
            let found = at.folders.iter().position(|folder| folder.name == part);
            let position = match found {
                Some(position) => position,
                None => {
                    at.folders.push(Folder {
                        name: part,
                        ..Folder::default()
                    });
                    at.folders.len() - 1
                }
            };
            at = &mut at.folders[position];
        }
        at.files.push(index);
    }
    let mut rows = Vec::new();
    emit(&root, 0, "", closed, keep_open, &mut rows);
    rows
}

fn emit(
    folder: &Folder<'_>,
    depth: usize,
    prefix: &str,
    closed: &std::collections::HashSet<String>,
    keep_open: Option<usize>,
    rows: &mut Vec<TreeRow>,
) {
    for child in &folder.folders {
        let mut name = child.name.to_owned();
        let mut chain = child;
        while chain.files.is_empty() && chain.folders.len() == 1 {
            chain = &chain.folders[0];
            name.push('/');
            name.push_str(chain.name);
        }
        let path = format!("{prefix}{name}");
        let mut files = Vec::new();
        chain.every_file(&mut files);
        let open = !closed.contains(&path) || keep_open.is_some_and(|kept| files.contains(&kept));
        rows.push(TreeRow::Folder {
            path: path.clone(),
            name,
            depth,
            files,
            open,
        });
        if open {
            emit(
                chain,
                depth + 1,
                &format!("{path}/"),
                closed,
                keep_open,
                rows,
            );
        }
    }
    rows.extend(
        folder
            .files
            .iter()
            .map(|&index| TreeRow::File { index, depth }),
    );
}

pub type MarkHandler = Rc<dyn Fn(&[FileId], bool, &mut Window, &mut App)>;

pub type FolderHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;

fn glyph_colour(glyph: &str, cx: &App) -> gpui_kit::Hsla {
    let theme = cx.theme();
    match glyph {
        "A" => theme.success,
        "D" => theme.danger,
        "M" => theme.warning,
        "R" => theme.info,
        _ => theme.muted_foreground,
    }
}

fn indent(depth: usize) -> gpui_kit::Rems {
    // The checkbox stands a quarter of a rem inside its lane, behind the row's
    // focus border.
    rems(INDENT + depth as f32)
}

fn check_lane() -> gpui_kit::Div {
    div()
        .flex_shrink_0()
        .w(rems(1.5))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
}

fn size_blocks(added: usize, removed: usize, cx: &App) -> AnyElement {
    const BLOCKS: usize = 5;
    let total = added + removed;
    let theme = cx.theme();
    let filled = if total == 0 {
        0
    } else {
        // 1–3 lines one block, then one more for each fourfold.
        (((total as f32 + 1.).log2() / 2.).round() as usize).clamp(1, BLOCKS)
    };
    let green = if total == 0 {
        0
    } else {
        ((added as f32 / total as f32) * filled as f32).round() as usize
    };
    let red = filled - green.min(filled);
    let block =
        |colour: gpui_kit::Hsla| div().w(rems(0.375)).h(rems(0.625)).rounded_xs().bg(colour);
    div()
        .flex_shrink_0()
        .flex()
        .gap(rems(0.125))
        .children((0..green.min(filled)).map(|_| block(theme.success)))
        .children((0..red).map(|_| block(theme.danger)))
        .children((filled..BLOCKS).map(|_| block(theme.border)))
        .into_any_element()
}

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
        sent,
        threads,
        provider,
        mark,
        updated,
        selected,
        keyboard,
        depth,
        on_mark,
    } = state;
    let theme = cx.theme();
    let id = entry.id.clone();
    let mut tooltip = entry.tooltip();
    if entry.added + entry.removed > 0 {
        tooltip.push_str(&format!("\n+{} −{}", entry.added, entry.removed));
    }
    if let Some(note) = &note {
        tooltip.push('\n');
        tooltip.push_str(note);
    }
    let coverage = mark.map(coverage_lane);
    if let Some(lane) = &coverage {
        tooltip.push('\n');
        tooltip.push_str(&lane.name);
    }
    let reviewed = coverage.as_ref().is_some_and(|lane| lane.reviewed);
    let own_tick = matches!(
        mark,
        Some(FileMark::Reviewed {
            plugin: None,
            automatic: false,
            ..
        })
    );
    let unsent = findings.saturating_sub(sent);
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
        .h(row_height(window))
        .flex()
        .items_center()
        .gap_1p5()
        .pl(indent(depth))
        .pr(proofread_theme::INSET)
        .text_size(proofread_theme::SMALL)
        .text_color(if reviewed {
            theme.muted_foreground
        } else {
            theme.foreground
        })
        .when(selected, |this| this.bg(theme.list_active))
        .when(!selected, |this| {
            this.hover(|style| style.bg(theme.list_hover))
        })
        // The inset is reserved on every row, so taking the keys moves nothing.
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .when(selected && keyboard, |this| {
            this.font_semibold().border_color(theme.ring)
        })
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
        })
        .when_some(mark.filter(|_| on_mark.is_some()), |this, mark| {
            let on_mark = on_mark.clone().expect("checked above");
            let file = entry.id.clone();
            let checked = matches!(mark, FileMark::Reviewed { .. });
            this.child(
                check_lane().child(
                    gpui_kit::component::checkbox::Checkbox::new(SharedString::from(format!(
                        "proofread-file-check/{}",
                        entry.id.as_str()
                    )))
                    .checked(checked)
                    .tab_stop(false)
                    .accessibility_label(if checked {
                        format!("Mark {} not reviewed", entry.path)
                    } else {
                        format!("Mark {} reviewed", entry.path)
                    })
                    .on_click(move |checked: &bool, window, cx| {
                        cx.stop_propagation();
                        on_mark(std::slice::from_ref(&file), *checked, window, cx);
                    }),
                ),
            )
        })
        .child(
            div()
                .flex_shrink_0()
                .w(rems(0.875))
                .text_center()
                .font_family(theme.mono_font_family.clone())
                .font_semibold()
                .text_color(glyph_colour(entry.change.glyph, cx))
                .child(entry.change.glyph),
        )
        .child(
            div()
                .id(SharedString::from(format!(
                    "proofread-file-name/{}",
                    entry.id.as_str()
                )))
                .test_support()
                .aria_label(entry.name().to_owned())
                .min_w_0()
                .flex_shrink(1.)
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis_middle()
                .child(entry.name().to_owned()),
        )
        .when(!entry.change.is_plain(), |this| {
            this.child(
                div()
                    .min_w_0()
                    .flex_shrink(1.)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(theme.muted_foreground)
                    .child(entry.change.brief().to_owned()),
            )
        })
        .child(div().flex_1())
        .when(updated, |this| {
            let (text, name) = match mark {
                Some(FileMark::Earlier { why, .. }) => (
                    "Look again",
                    format!(
                        "Changed since your last read; you had reviewed it and it needs another \
                         look: {}",
                        why.phrase()
                    ),
                ),
                _ => ("Updated", "Changed since your last read".to_owned()),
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
                        .text_color(theme.primary)
                        .child("Look again"),
                )
            },
        )
        .when(unsent > 0, |this| {
            this.child(count_chip(
                format!("proofread-row-findings/{}", entry.id.as_str()),
                IconName::MessageSquare,
                unsent,
                findings_words(unsent),
                proofread_theme::look(cx).finding,
            ))
        })
        .when(sent > 0, |this| {
            this.child(count_chip(
                format!("proofread-row-sent/{}", entry.id.as_str()),
                IconName::CircleCheck,
                sent,
                format!("{sent} sent"),
                theme.muted_foreground,
            ))
        })
        .when(threads > 0, |this| {
            this.child(count_chip(
                format!("proofread-row-threads/{}", entry.id.as_str()),
                IconName::MessageCircle,
                threads,
                threads_words(threads),
                theme.muted_foreground,
            ))
        })
        .child(coverage_cell(
            &entry.id,
            coverage.map(|lane| {
                if own_tick && on_mark.is_some() {
                    Lane { icon: None, ..lane }
                } else {
                    lane
                }
            }),
            theme,
        ))
        .child(size_blocks(entry.added, entry.removed, cx))
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx);
        })
        .into_any_element()
}

fn count_chip(
    id: String,
    icon: IconName,
    count: usize,
    words: String,
    colour: gpui_kit::Hsla,
) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .role(Role::Label)
        .test_support()
        .aria_label(words)
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_0p5()
        .text_color(colour)
        .child(Icon::new(icon).size_3())
        .child(count.to_string())
        .into_any_element()
}

pub struct FolderState {
    pub reviewed: Option<usize>,
    pub holds_selection: bool,
    pub on_toggle: FolderHandler,
    pub on_mark: Option<MarkHandler>,
    pub ids: Vec<FileId>,
}

pub fn folder_row(
    path: &str,
    name: &str,
    depth: usize,
    open: bool,
    state: FolderState,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let FolderState {
        reviewed,
        holds_selection,
        on_toggle,
        on_mark,
        ids,
    } = state;
    let count = ids.len();
    let toggled = path.to_owned();
    let label = match reviewed {
        Some(done) => format!("Folder {path}, {done} of {count} reviewed"),
        None if count == 1 => format!("Folder {path}, 1 file"),
        None => format!("Folder {path}, {count} files"),
    };
    div()
        .id(SharedString::from(format!("proofread-folder/{path}")))
        .role(Role::TreeItem)
        .test_support()
        .aria_label(label)
        .aria_expanded(open)
        .flex_shrink_0()
        .w_full()
        .h(row_height(window))
        .flex()
        .items_center()
        .gap_1p5()
        .pl(indent(depth))
        .pr(proofread_theme::INSET)
        .text_size(proofread_theme::SMALL)
        .text_color(theme.foreground)
        .when(holds_selection && !open, |this| this.bg(theme.list_active))
        .hover(|style| style.bg(theme.list_hover))
        .when_some(reviewed.zip(on_mark), |this, (done, on_mark)| {
            let all = done == count;
            this.child(
                check_lane().child(
                    gpui_kit::component::checkbox::Checkbox::new(SharedString::from(format!(
                        "proofread-folder-check/{path}"
                    )))
                    .checked(all)
                    .indeterminate(done > 0 && !all)
                    .tab_stop(false)
                    .accessibility_label(if all {
                        format!("Mark every file in {path} not reviewed")
                    } else {
                        format!("Mark every file in {path} reviewed")
                    })
                    .on_click(move |_: &bool, window, cx| {
                        cx.stop_propagation();
                        on_mark(&ids, !all, window, cx);
                    }),
                ),
            )
        })
        .child(
            div()
                .flex_shrink_0()
                .w(rems(0.875))
                .flex()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size_3p5(),
                ),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis_middle()
                .font_medium()
                .child(name.to_owned()),
        )
        .children(reviewed.map(|done| {
            div()
                .flex_shrink_0()
                .text_color(theme.muted_foreground)
                .child(format!("{done}/{count}"))
        }))
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_toggle(&toggled, window, cx);
        })
        .into_any_element()
}

struct Lane {
    icon: Option<IconName>,
    name: String,
    reviewed: bool,
}

fn coverage_lane(mark: &FileMark) -> Lane {
    match mark {
        FileMark::Unreviewed => Lane {
            icon: None,
            name: mark.describe(),
            reviewed: false,
        },
        FileMark::Reviewed {
            plugin: Some(_), ..
        } => Lane {
            icon: Some(IconName::Diamond),
            name: mark.describe(),
            reviewed: true,
        },
        FileMark::Reviewed {
            automatic: true, ..
        } => Lane {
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

pub fn row_height(window: &Window) -> Pixels {
    window.rem_size() * ROW_HEIGHT_REMS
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

    fn shape(rows: &[TreeRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                TreeRow::Folder {
                    name,
                    depth,
                    files,
                    open,
                    ..
                } => format!(
                    "{}{}/ {files:?}{}",
                    "  ".repeat(*depth),
                    name,
                    if *open { "" } else { " closed" }
                ),
                TreeRow::File { index, depth } => format!("{}{index}", "  ".repeat(*depth)),
            })
            .collect()
    }

    #[test]
    fn the_tree_compacts_single_folder_chains_and_lists_root_files_last() {
        let paths = [
            "crates/a/src/lib.rs",
            "crates/x/src/forge/pull.rs",
            "crates/x/src/forge.rs",
            "crates/x/Cargo.toml",
            "README.md",
        ];
        let rows = tree_rows(
            paths.iter().copied().enumerate(),
            &std::collections::HashSet::new(),
            None,
        );
        assert_eq!(
            shape(&rows),
            [
                "crates/ [0, 1, 2, 3]",
                "  a/src/ [0]",
                "    0",
                "  x/ [1, 2, 3]",
                "    src/ [1, 2]",
                "      forge/ [1]",
                "        1",
                "      2",
                "    3",
                "4",
            ]
        );
    }

    #[test]
    fn a_closed_folder_hides_its_files_unless_it_holds_the_selected_one() {
        let paths = ["a/one.rs", "a/two.rs", "b/three.rs"];
        let closed: std::collections::HashSet<String> =
            ["a".to_owned(), "b".to_owned()].into_iter().collect();
        let rows = tree_rows(paths.iter().copied().enumerate(), &closed, Some(1));
        assert_eq!(shape(&rows), ["a/ [0, 1]", "  0", "  1", "b/ [2] closed"]);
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
