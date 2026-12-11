//! The reading position and the scroll of one diff.
//!
//! [`ReadingScroll`] is the one place that knows which file the reviewer is at,
//! which of its changes is the current one, and what the diff's scroll shows.
//! The Kit's diff component reports nothing about scrolling (its list state is
//! private), so the scroll is read from Proofread's own paint-time sentinels:
//! each file header and each file's end marker report themselves while they are
//! painted, and one reconciliation after the diff has painted turns those
//! reports into "the file at the top" and "this file's end was on screen".
//!
//! It is not tied to a review. A review's reading view and a commit's files
//! stacked on the repository view give it the files they hold and ask the same
//! four things: bring this file or change to the top, which file is at the
//! top, has this file's end been on screen, and what is the reading position.
//!
//! The Kit resets the scroll and the line selection on every `set_files`, keeps
//! only the collapsed files it still has, and colours files again from the
//! first one. So the files are handed over as seldom as the layout allows, and
//! every hand-over goes through [`ReadingScroll::show`], which puts the
//! collapsed files, the scroll and the line selection back. What is collapsed
//! is the reader's to say ([`ReadingScroll::collapse`]); the Kit's own chevron
//! reports a toggle, which [`ReadingScroll::note_toggled`] keeps in step.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState};
use gpui_kit::{
    App, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    canvas, div, px, rems,
};

/// How the diff holds the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Every file in one scroll.
    Continuous,
    /// The file the reviewer is at, alone.
    Single,
}

/// One file as the reading position knows it.
#[derive(Clone)]
pub(crate) struct ReadFile {
    /// The path the file's header shows, which is also the diff's own name for it.
    pub path: String,
    /// What the diff draws for the file. A file with no text gets a header-only
    /// document in Continuous, so it keeps its place in the scroll; it is held
    /// alone in Single only when it has text to show.
    pub document: DiffFile,
    /// Whether the document has lines to read.
    pub has_text: bool,
    /// Where each change starts, in the file's own lines.
    pub changes: Vec<Option<DiffLinePosition>>,
}

/// How far below the top of the viewport a header's own content may start and
/// still be the file at the top: the header's shell keeps a border and padding
/// above its content.
///
/// Read from the window where it is painted, so it follows the interface's zoom.
fn header_slack(window: &Window) -> Pixels {
    rems(0.75).to_pixels(window.rem_size())
}

/// What a header or an end marker reported while it was painted.
#[derive(Default)]
struct Frame {
    /// The top of the area the diff paints in, when anything painted.
    viewport_top: Option<Pixels>,
    /// [`header_slack`] at that paint.
    header_slack: Pixels,
    /// The headers that were painted, with where each one starts.
    headers: Vec<(String, Pixels)>,
    /// The rows of a file's body that were painted, with where each one starts:
    /// anchors on the lines of every file, and the end markers.
    bodies: Vec<(String, Pixels)>,
    /// The end markers that were painted, and whether each lay wholly inside
    /// the viewport.
    ends: Vec<(String, bool)>,
    /// Whether the marker on the end of the selected lines was painted, and lay
    /// wholly inside the viewport.
    cursor: Option<bool>,
    /// The same for the composer that is open, which is taller than its line.
    composer: Option<bool>,
    /// The same for the reply that is open under a thread.
    reply: Option<bool>,
}

/// A scroll the reading position asked for and the paint has not shown yet.
///
/// Until the file asked for is the one at the top, what the sentinels report is
/// the scroll before the request, and following it would undo the request.
struct Landing {
    file: usize,
    frames: u8,
}

/// What one frame's reports came to.
#[derive(Default)]
pub struct Settled {
    /// The file now at the top, when it is not the one the position names and
    /// the reviewer got there by scrolling.
    pub scrolled_to: Option<usize>,
    /// The file at the top of a continuous scroll, once any scroll the position
    /// asked for has landed: every file before it has scrolled out of the top.
    pub top: Option<usize>,
    /// The end markers painted, and whether each was wholly on screen.
    pub ends: Vec<(String, bool)>,
    /// The files whose headers were painted, in order, and the file after the
    /// last of them: the ones near the view.
    pub near: Vec<usize>,
    /// Whether the marker on the end of the selected lines was wholly on screen,
    /// or `None` when it was not painted.
    pub cursor: Option<bool>,
    /// The same for the composer that is open.
    pub composer: Option<bool>,
    /// The same for the reply that is open under a thread.
    pub reply: Option<bool>,
}

/// The reading position and the scroll of one diff.
pub(crate) struct ReadingScroll {
    diff: Entity<DiffState>,
    files: Vec<ReadFile>,
    by_path: HashMap<String, usize>,
    file: usize,
    change: usize,
    /// Whether the position is the file itself (its header at the top) rather
    /// than one of its changes.
    at_header: bool,
    layout: Layout,
    /// What the diff holds now: every file, or one file's index, or nothing.
    held: Held,
    landing: Option<Landing>,
    /// The files whose end has been wholly on screen since they were loaded.
    ended: HashSet<String>,
    /// The files shown as their header alone.
    collapsed: HashSet<String>,
    frame: Rc<RefCell<Frame>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Nothing,
    Everything,
    One(usize),
}

impl ReadingScroll {
    pub fn new(diff: Entity<DiffState>) -> Self {
        Self {
            diff,
            files: Vec::new(),
            by_path: HashMap::new(),
            file: 0,
            change: 0,
            at_header: true,
            layout: Layout::Continuous,
            held: Held::Nothing,
            landing: None,
            ended: HashSet::new(),
            collapsed: HashSet::new(),
            frame: Rc::default(),
        }
    }

    /// Take the files of a new set, at their first file and first change. The
    /// diff holds nothing until [`Self::show`].
    pub fn load(&mut self, files: Vec<ReadFile>) {
        self.by_path = files
            .iter()
            .enumerate()
            .map(|(index, file)| (file.path.clone(), index))
            .collect();
        self.files = files;
        self.file = 0;
        self.change = 0;
        self.at_header = true;
        self.held = Held::Nothing;
        self.landing = None;
        self.ended.clear();
        self.collapsed.clear();
        *self.frame.borrow_mut() = Frame::default();
    }

    /// Drop every file.
    pub fn clear<T: 'static>(&mut self, cx: &mut Context<T>) {
        self.load(Vec::new());
        self.diff
            .update(cx, |state, cx| state.set_files(Vec::<DiffFile>::new(), cx));
    }

    pub fn files(&self) -> &[ReadFile] {
        &self.files
    }

    /// The index of the file shown at `path`.
    pub fn index_of(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// The file the reading position is at.
    pub fn file(&self) -> usize {
        self.file
    }

    /// The current change within that file.
    pub fn change(&self) -> usize {
        self.change
    }

    /// Whether the position is the file itself rather than one of its changes.
    pub(crate) fn at_header(&self) -> bool {
        self.at_header
    }

    /// How many changes file `index` has.
    pub(crate) fn changes_in(&self, index: usize) -> usize {
        self.files.get(index).map_or(0, |file| file.changes.len())
    }

    /// Put the reading position on a file and one of its changes, clamped to
    /// what exists. It does not scroll.
    pub fn select(&mut self, file: usize, change: usize, at_header: bool) {
        let Some(count) = Some(self.files.len()).filter(|count| *count > 0) else {
            return;
        };
        self.file = file.min(count - 1);
        let changes = self.changes_in(self.file);
        self.change = if changes == 0 {
            0
        } else {
            change.min(changes - 1)
        };
        self.at_header = at_header;
    }

    /// Whether the end of file `path` has been wholly on screen.
    pub(crate) fn end_seen(&self, path: &str) -> bool {
        self.ended.contains(path)
    }

    /// Count the end of file `path` as seen: for a file that came again in a
    /// new set unchanged, so what was seen of it is not lost.
    pub(crate) fn mark_ended(&mut self, path: &str) {
        if self.by_path.contains_key(path) {
            self.ended.insert(path.to_owned());
        }
    }

    /// Whether file `path` is shown as its header alone.
    pub(crate) fn is_collapsed(&self, path: &str) -> bool {
        self.collapsed.contains(path)
    }

    /// Show file `path` as its header alone, or open it. The diff is not handed
    /// its files again, and what is on screen stays where it is.
    pub(crate) fn collapse<T: 'static>(
        &mut self,
        path: &str,
        collapsed: bool,
        cx: &mut Context<T>,
    ) {
        if !self.by_path.contains_key(path) {
            return;
        }
        let changed = if collapsed {
            self.collapsed.insert(path.to_owned())
        } else {
            self.collapsed.remove(path)
        };
        if changed {
            self.apply_collapsed(cx);
        }
    }

    /// Open the file the position is at, to read one of its changes.
    pub(crate) fn open_current<T: 'static>(&mut self, cx: &mut Context<T>) {
        if let Some(file) = self.files.get(self.file) {
            let path = file.path.clone();
            self.collapse(&path, false, cx);
        }
    }

    /// The Kit's chevron collapsed or opened a file: keep the set in step.
    pub(crate) fn note_toggled(&mut self, path: &str, collapsed: bool) {
        if collapsed {
            self.collapsed.insert(path.to_owned());
        } else {
            self.collapsed.remove(path);
        }
    }

    /// Make the diff's collapsed files the set held here, in at most two
    /// rebuilds.
    fn apply_collapsed<T: 'static>(&self, cx: &mut Context<T>) {
        let (mut close, mut open) = (Vec::new(), Vec::new());
        {
            let state = self.diff.read(cx);
            for (index, file) in self.files.iter().enumerate() {
                if !self.holds(index) {
                    continue;
                }
                let wanted = self.collapsed.contains(&file.path);
                if wanted != state.is_file_collapsed(&file.path) {
                    let path = gpui_kit::SharedString::from(file.path.clone());
                    if wanted {
                        close.push(path);
                    } else {
                        open.push(path);
                    }
                }
            }
        }
        if !close.is_empty() {
            self.diff
                .update(cx, |state, cx| state.set_files_collapsed(close, true, cx));
        }
        if !open.is_empty() {
            self.diff
                .update(cx, |state, cx| state.set_files_collapsed(open, false, cx));
        }
    }

    /// Hold what the layout and the position call for. Returns whether the
    /// files were handed to the diff again, which put its scroll back at the top
    /// and then back where the reading position is.
    pub fn show<T: 'static>(&mut self, layout: Layout, cx: &mut Context<T>) -> bool {
        self.layout = layout;
        let wanted = match layout {
            Layout::Continuous if self.files.is_empty() => Held::Nothing,
            Layout::Continuous => Held::Everything,
            Layout::Single => match self.files.get(self.file) {
                Some(file) if file.has_text => Held::One(self.file),
                _ => Held::Nothing,
            },
        };
        if wanted == self.held {
            return false;
        }
        let selection = self.diff.read(cx).selected_lines();
        let documents: Vec<DiffFile> = match wanted {
            Held::Nothing => Vec::new(),
            Held::Everything => self
                .files
                .iter()
                .map(|file| file.document.clone())
                .collect(),
            Held::One(index) => vec![self.files[index].document.clone()],
        };
        self.held = wanted;
        self.diff
            .update(cx, |state, cx| state.set_files(documents, cx));
        self.apply_collapsed(cx);
        self.bring_to_top(cx);
        if let Some(range) = selection {
            self.diff
                .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        }
        true
    }

    /// Replace the file at `index` with `file`, the same file with more of its
    /// content loaded, keeping the reading position, what is collapsed and
    /// what was seen. Where the diff held it, the diff is handed the files
    /// again at the line that was at its top.
    pub(crate) fn replace_file<T: 'static>(
        &mut self,
        index: usize,
        file: ReadFile,
        cx: &mut Context<T>,
    ) {
        let Some(slot) = self.files.get_mut(index) else {
            return;
        };
        if slot.path != file.path {
            return;
        }
        *slot = file;
        if self.file == index {
            let changes = self.changes_in(index);
            self.change = self.change.min(changes.saturating_sub(1));
        }
        match self.held {
            Held::Everything => {
                let top = {
                    let diff = self.diff.read(cx);
                    diff.top_visible_line(DiffSide::Modified)
                        .or_else(|| diff.top_visible_line(DiffSide::Original))
                };
                let selection = self.diff.read(cx).selected_lines();
                let documents: Vec<DiffFile> = self
                    .files
                    .iter()
                    .map(|file| file.document.clone())
                    .collect();
                self.diff
                    .update(cx, |state, cx| state.set_files(documents, cx));
                self.apply_collapsed(cx);
                match top {
                    Some(top) => self
                        .diff
                        .update(cx, |state, cx| state.scroll_to_line(top, cx)),
                    None => self.bring_to_top(cx),
                }
                if let Some(range) = selection {
                    self.diff
                        .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
                }
            }
            // One file at a time: the file now with text is held when it is
            // the one on show.
            Held::One(_) | Held::Nothing => {
                self.held = Held::Nothing;
                self.show(self.layout, cx);
            }
        }
    }

    /// Change how a file's two sides are drawn, and keep the reading position.
    pub(crate) fn set_split<T: 'static>(&mut self, split: bool, cx: &mut Context<T>) {
        let mode = if split {
            DiffMode::Split
        } else {
            DiffMode::Unified
        };
        if self.diff.read(cx).mode() == mode {
            return;
        }
        self.diff.update(cx, |state, cx| state.set_mode(mode, cx));
        self.bring_to_top(cx);
    }

    /// Bring the current change, or the current file where the position is the
    /// file, to the top of the diff.
    pub(crate) fn bring_to_top<T: 'static>(&mut self, cx: &mut Context<T>) {
        let Some(file) = self.files.get(self.file) else {
            return;
        };
        if !self.holds(self.file) {
            return;
        }
        self.landing = Some(Landing {
            file: self.file,
            frames: 0,
        });
        // A collapsed file has no change on show: the scroll goes to its header,
        // and the Kit does not open it, as it would for a line.
        let line = (!self.at_header && !self.collapsed.contains(&file.path))
            .then(|| file.changes.get(self.change).cloned().flatten())
            .flatten();
        let path = file.path.clone();
        match line {
            Some(line) => self
                .diff
                .update(cx, |state, cx| state.scroll_to_line(line, cx)),
            None => self
                .diff
                .update(cx, |state, cx| state.scroll_to_file(&path, cx)),
        }
    }

    /// Bring the header of the file at `path` to the top, whichever file the
    /// reading position is at, and leave the position where it is: the file is
    /// opened to be written on, not stepped to.
    pub(crate) fn bring_file_to_top<T: 'static>(&mut self, path: &str, cx: &mut Context<T>) {
        let Some(index) = self.index_of(path) else {
            return;
        };
        if !self.holds(index) {
            return;
        }
        self.landing = Some(Landing {
            file: index,
            frames: 0,
        });
        self.diff
            .update(cx, |state, cx| state.scroll_to_file(path, cx));
    }

    /// Bring one line of the current file to the top.
    pub(crate) fn bring_line_to_top<T: 'static>(
        &mut self,
        line: DiffLinePosition,
        cx: &mut Context<T>,
    ) {
        if !self.holds(self.file) {
            return;
        }
        self.landing = Some(Landing {
            file: self.file,
            frames: 0,
        });
        // A line is read where it is: its file opens, and a mark on it stays.
        let path = line.path().to_string();
        self.collapse(&path, false, cx);
        self.diff
            .update(cx, |state, cx| state.scroll_to_line(line, cx));
    }

    /// Whether the diff holds file `index`.
    fn holds(&self, index: usize) -> bool {
        match self.held {
            Held::Nothing => false,
            Held::Everything => index < self.files.len(),
            Held::One(held) => held == index,
        }
    }

    /// The sentinels the diff's headers and annotations are drawn with.
    pub(crate) fn sentinels(&self) -> Sentinels {
        Sentinels {
            frame: Rc::clone(&self.frame),
        }
    }

    /// Turn what the last frame's sentinels reported into the file at the top
    /// and the ends that were seen. The position follows the scroll only in
    /// Continuous, and not while a scroll the position asked for has not landed.
    pub fn settle(&mut self) -> Settled {
        let frame = std::mem::take(&mut *self.frame.borrow_mut());
        let mut settled = Settled {
            cursor: frame.cursor,
            composer: frame.composer,
            reply: frame.reply,
            ..Settled::default()
        };
        for (path, visible) in &frame.ends {
            if *visible {
                self.ended.insert(path.clone());
            }
        }
        settled.ends = frame.ends;
        let index = |path: &str| self.by_path.get(path).copied();
        let mut headers: Vec<(usize, Pixels)> = frame
            .headers
            .iter()
            .filter_map(|(path, top)| index(path).map(|index| (index, *top)))
            .collect();
        headers.sort_by_key(|(index, _)| *index);
        // The topmost thing painted says which file is at the top: a row of a
        // file's body is in that file; a header at the top is its file's, and a
        // header below the top has the file before it above it.
        let mut painted: Vec<(Pixels, usize, bool)> = headers
            .iter()
            .map(|(file, y)| (*y, *file, true))
            .chain(
                frame
                    .bodies
                    .iter()
                    .filter_map(|(path, y)| index(path).map(|file| (*y, file, false))),
            )
            .collect();
        painted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let top = match (&self.held, painted.first(), frame.viewport_top) {
            (Held::One(index), ..) => Some(*index),
            (Held::Everything, Some((y, file, true)), Some(viewport_top)) => {
                if *y <= viewport_top + frame.header_slack {
                    Some(*file)
                } else {
                    Some(file.saturating_sub(1))
                }
            }
            (Held::Everything, Some((_, file, false)), _) => Some(*file),
            _ => None,
        };
        let near_last = headers.last().map(|(index, _)| index + 1);
        settled.near = headers
            .iter()
            .map(|(index, _)| *index)
            .chain(near_last.filter(|next| *next < self.files.len()))
            .collect();
        if let Some(landing) = &mut self.landing {
            if top == Some(landing.file) || landing.frames >= 3 {
                self.landing = None;
            } else {
                landing.frames += 1;
                return settled;
            }
        }
        if self.layout == Layout::Continuous {
            settled.top = top;
        }
        if let Some(top) = top
            && self.layout == Layout::Continuous
            && top != self.file
        {
            settled.scrolled_to = Some(top);
        }
        settled
    }
}

/// The paint-time sentinels of one diff: what a header or an end marker says
/// about itself while it is painted. They only record; the reading position
/// decides what the records mean in [`ReadingScroll::settle`].
#[derive(Clone)]
pub(crate) struct Sentinels {
    frame: Rc<RefCell<Frame>>,
}

impl Sentinels {
    /// The sentinel a file header carries. It reports where the header starts
    /// whenever it is painted in the scroll.
    ///
    /// The diff pins a copy of the header of the file at the top over the
    /// viewport, clipped to the header's own height. That copy says nothing of
    /// where the file is, so a header painted in a clip no taller than a few
    /// headers is not reported.
    pub(crate) fn header_sentinel(&self, path: &str) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        let path = path.to_owned();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if window.content_mask().bounds.size.height < bounds.size.height * 3. {
                    return;
                }
                let mut frame = frame.borrow_mut();
                frame.viewport_top = Some(window.content_mask().bounds.top());
                frame.header_slack = header_slack(window);
                frame.headers.push((path.clone(), bounds.top()));
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// The sentinel an anchor on a line of a file carries: it reports where the
    /// line is whenever it is painted, so a scroll inside a long file, with no
    /// header or end on screen, still says which file is at the top.
    pub(crate) fn anchor_sentinel(&self, path: &str) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        let path = path.to_owned();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let mut frame = frame.borrow_mut();
                frame.viewport_top = Some(window.content_mask().bounds.top());
                frame.header_slack = header_slack(window);
                frame.bodies.push((path.clone(), bounds.top()));
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// The sentinel the marker on the end of the selection carries: it reports
    /// whether the line was painted and lay wholly inside the diff's viewport.
    pub(crate) fn cursor_sentinel(&self) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let viewport = window.content_mask().bounds;
                let visible =
                    bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom();
                let mut frame = frame.borrow_mut();
                frame.viewport_top = Some(viewport.top());
                frame.cursor = Some(visible);
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// The sentinel an open composer carries: the same report as
    /// [`Self::cursor_sentinel`], for the composer as a whole.
    pub(crate) fn composer_sentinel(&self) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let viewport = window.content_mask().bounds;
                let visible =
                    bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom();
                frame.borrow_mut().composer = Some(visible);
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// The sentinel an open reply carries: the same report as
    /// [`Self::composer_sentinel`], for the reply under a thread.
    pub(crate) fn reply_sentinel(&self) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let viewport = window.content_mask().bounds;
                let visible =
                    bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom();
                frame.borrow_mut().reply = Some(visible);
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// The sentinel an end marker carries: it reports whether the marker lies
    /// wholly inside the diff's viewport.
    pub(crate) fn end_sentinel(&self, path: &str) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        let path = path.to_owned();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let viewport = window.content_mask().bounds;
                let visible = bounds.size.height > gpui_kit::Pixels::ZERO
                    && bounds.top() >= viewport.top()
                    && bounds.bottom() <= viewport.bottom();
                let mut frame = frame.borrow_mut();
                frame.viewport_top = Some(viewport.top());
                frame.ends.push((path.clone(), visible));
                frame.bodies.push((path.clone(), bounds.top()));
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// The sentinel painted after the diff: it is the moment the reports of one
    /// frame are complete. It calls `settled` once per frame.
    pub(crate) fn frame_end(
        &self,
        settled: impl Fn(&mut Window, &mut App) + 'static,
    ) -> gpui_kit::AnyElement {
        canvas(|_, _, _| (), move |_, (), window, cx| settled(window, cx))
            .absolute()
            .w(px(1.)) // house-lint: allow raw-px a one-pixel end-of-frame marker, not drawn
            .h(px(1.)) // house-lint: allow raw-px a one-pixel end-of-frame marker, not drawn
            .into_any_element()
    }
}

/// The identity of the marker drawn under a file's last line.
const END_MARKER: &str = "proofread-diff-end/";

/// The identity of the marker that says where one file's diff ends.
pub(crate) fn end_marker_id(path: &str) -> ElementId {
    ElementId::Name(format!("{END_MARKER}{path}").into())
}

/// The path an end marker's identity names, when it is one.
pub(crate) fn end_path(id: &ElementId) -> Option<String> {
    match id {
        ElementId::Name(name) => name.strip_prefix(END_MARKER).map(str::to_owned),
        _ => None,
    }
}

/// The line under a file's last line: the diff of the file is over.
///
/// `space` is the room kept under the last file of a continuous scroll, so that
/// file can reach the top and its last line can leave it; it says in words what
/// it is, so it is never taken for a fault.
pub(crate) fn end_marker(
    path: String,
    sentinel: impl IntoElement,
    space: Option<(Pixels, &'static str)>,
    cx: &mut App,
) -> gpui_kit::AnyElement {
    let text = format!("End of the diff of {path}");
    let theme = cx.theme();
    div()
        .id(end_marker_id(&path))
        .flex()
        .flex_col()
        // Drawn as the gap between one file and the next, in the panel's
        // colour, rather than as a line of words: a file ends where the space
        // starts. The words stay its accessible name. It fills the padding the
        // diff gives an annotation, so the gap runs edge to edge.
        .child(
            div()
                .id(format!("proofread-diff-end-line/{path}"))
                .role(Role::Label)
                .test_support()
                .aria_label(text)
                .relative()
                .mx(gpui_kit::rems(-0.75))
                .my(gpui_kit::rems(-0.75))
                .h(gpui_kit::rems(1.5))
                .bg(proofread_theme::look(cx).panel)
                .border_t_1()
                .border_color(theme.border)
                .child(sentinel),
        )
        .children(space.map(|(height, words)| {
            div()
                .id("proofread-review-end")
                .role(Role::Label)
                .test_support()
                .aria_label(words)
                .h(height)
                .px_3()
                .py_3()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(words)
        }))
        .into_any_element()
}

/// Whether `window` is tall enough for [`end_marker`]'s space to be taller than
/// the diff's viewport: the window's own height is always more than the diff's.
pub(crate) fn room_for_last_file(window: &Window) -> Pixels {
    window.viewport_size().height
}

/// The room under the last file of a continuous scroll, and what it is.
pub(crate) fn review_end(
    space: Option<(Pixels, &'static str)>,
    cx: &mut App,
) -> gpui_kit::AnyElement {
    let theme = cx.theme();
    div()
        .children(space.map(|(height, words)| {
            div()
                .id("proofread-review-end")
                .role(Role::Label)
                .test_support()
                .aria_label(words)
                .h(height)
                .px_3()
                .py_3()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(words)
        }))
        .into_any_element()
}
