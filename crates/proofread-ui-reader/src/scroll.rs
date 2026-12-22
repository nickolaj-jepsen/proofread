use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState};
use gpui_kit::{
    App, Bounds, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, canvas, div, px, rems,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Continuous,
    Single,
}

#[derive(Clone)]
pub(crate) struct ReadFile {
    pub path: String,
    pub document: DiffFile,
    pub has_text: bool,
    pub changes: Vec<Option<DiffLinePosition>>,
}

/// How far below the top of the viewport a header's own content may start and
/// still be the file at the top: the header's shell keeps a border and padding
/// above its content.
fn header_slack(window: &Window) -> Pixels {
    rems(0.75).to_pixels(window.rem_size())
}

/// What the file header pinned over the top of the diff covers.
const PINNED_HEADER: gpui_kit::Rems = proofread_theme::at_base(40.);

fn pinned_header(window: &Window) -> Pixels {
    PINNED_HEADER.to_pixels(window.rem_size())
}

/// How many rows of code it covers, if none of them is wrapped. The Kit sets
/// code at this line height.
fn rows_under_the_header(cx: &App) -> f32 {
    const LINE_HEIGHT: f32 = 1.6;
    let row = f32::from(cx.theme().mono_font_size) / 16. * LINE_HEIGHT;
    PINNED_HEADER.0 / row
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    Whole,
    /// Its top is above the view or under the pinned header.
    CutAbove,
    CutBelow,
}

#[derive(Default)]
struct Frame {
    viewport_top: Option<Pixels>,
    header_slack: Pixels,
    headers: Vec<(String, Pixels)>,
    header_height: Pixels,
    bodies: Vec<(String, Pixels)>,
    ends: Vec<(String, bool)>,
    cursor: Option<InView>,
    composer: Option<InView>,
    is_card_drawn: bool,
    reply: Option<Seen>,
    /// The bottom of the header pinned over the top of the diff.
    pinned_to: Option<Pixels>,
    /// A window's first layout can be so narrow that the header's words wrap
    /// over many lines, and the Kit keeps that height until it pins one again.
    is_pinned_too_tall: bool,
}

#[derive(Clone, Copy)]
struct InView {
    top: Pixels,
    in_viewport: bool,
}

impl InView {
    fn of(bounds: Bounds<Pixels>, viewport: Bounds<Pixels>) -> Self {
        Self {
            top: bounds.top(),
            in_viewport: bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
        }
    }

    /// The Kit scrolls a line clear of the header but for the header's border.
    fn is_clear_of(self, pinned_to: Option<Pixels>) -> bool {
        const BORDER: Pixels = gpui_kit::px(2.); // house-lint: allow raw-px borders are in pixels at every zoom
        self.in_viewport && pinned_to.is_none_or(|bottom| self.top + BORDER >= bottom)
    }
}

/// What its own row is to ask the list to bring into view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    Composer,
    /// The card about a name.
    Card,
    Reply,
    Folded(String),
}

/// Dropped after a few frames: a row scrolled to later must not move the diff
/// for something that happened while it was out of sight.
struct Request {
    what: Wanted,
    frames: u8,
}

/// Until the file asked for is the one at the top, what the sentinels report is
/// the scroll before the request, and following it would undo the request.
struct Landing {
    file: usize,
    frames: u8,
}

/// After the first the Kit knows how far to keep a line from the pinned header,
/// and after the second how high the rows above the line are. A line gone to
/// before that is put in place again after each.
const FIRST_FRAMES: u8 = 2;

#[derive(Default)]
pub struct Settled {
    pub scrolled_to: Option<usize>,
    pub top: Option<usize>,
    pub ends: Vec<(String, bool)>,
    pub near: Vec<usize>,
    pub cursor: Option<bool>,
    pub composer: Option<bool>,
    pub is_card_drawn: bool,
    pub reply: Option<Seen>,
}

/// The Kit's diff component reports nothing about scrolling (its list state is
/// private), so the scroll is read from Proofread's own paint-time sentinels.
pub(crate) struct ReadingScroll {
    diff: Entity<DiffState>,
    files: Vec<ReadFile>,
    by_path: HashMap<String, usize>,
    file: usize,
    change: usize,
    at_header: bool,
    layout: Layout,
    held: Held,
    landing: Option<Landing>,
    placed: Option<Placed>,
    /// How many of the [`FIRST_FRAMES`] were drawn, at a width to read at.
    first_frames: u8,
    /// The bottom of the pinned header in the last frame.
    pinned_to: Option<Pixels>,
    /// The share of each file's own header that is above the view, of those
    /// that were drawn last.
    out_of_view: HashMap<String, f32>,
    ended: HashSet<String>,
    collapsed: HashSet<String>,
    frame: Rc<RefCell<Frame>>,
    wanted: Rc<RefCell<Option<Request>>>,
    /// Lines with a card on them that the diff folds by default, and those of
    /// them opened since the files were last handed over.
    kept_open: Vec<DiffLinePosition>,
    opened: Vec<DiffLinePosition>,
    #[cfg(test)]
    rebuilds: std::cell::Cell<usize>,
}

/// The Kit puts a line it scrolls to below the pinned header, and names the
/// line under that header as the top one. Scrolling to the line it names would
/// move the view by the header each time, so the line asked for is kept, with
/// the one named once that was drawn.
struct Placed {
    line: DiffLinePosition,
    top: Option<DiffLinePosition>,
}

pub(crate) type TopLines = [Option<DiffLinePosition>; 2];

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
            placed: None,
            first_frames: 0,
            pinned_to: None,
            out_of_view: HashMap::new(),
            ended: HashSet::new(),
            collapsed: HashSet::new(),
            frame: Rc::default(),
            wanted: Rc::default(),
            kept_open: Vec::new(),
            opened: Vec::new(),
            #[cfg(test)]
            rebuilds: Default::default(),
        }
    }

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
        self.placed = None;
        self.ended.clear();
        self.collapsed.clear();
        self.opened.clear();
        *self.frame.borrow_mut() = Frame::default();
        *self.wanted.borrow_mut() = None;
    }

    pub(crate) fn want(&self, what: Wanted) {
        *self.wanted.borrow_mut() = Some(Request { what, frames: 4 });
    }

    pub fn clear<T: 'static>(&mut self, cx: &mut Context<T>) {
        self.load(Vec::new());
        self.diff
            .update(cx, |state, cx| state.set_files(Vec::<DiffFile>::new(), cx));
    }

    pub fn files(&self) -> &[ReadFile] {
        &self.files
    }

    pub fn index_of(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    pub fn file(&self) -> usize {
        self.file
    }

    pub fn change(&self) -> usize {
        self.change
    }

    pub(crate) fn at_header(&self) -> bool {
        self.at_header
    }

    pub(crate) fn changes_in(&self, index: usize) -> usize {
        self.files.get(index).map_or(0, |file| file.changes.len())
    }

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

    pub(crate) fn end_seen(&self, path: &str) -> bool {
        self.ended.contains(path)
    }

    pub(crate) fn forget_ends(&mut self) {
        self.ended.clear();
    }

    pub(crate) fn forget_end(&mut self, path: &str) {
        self.ended.remove(path);
    }

    pub(crate) fn mark_ended(&mut self, path: &str) {
        if self.by_path.contains_key(path) {
            self.ended.insert(path.to_owned());
        }
    }

    pub(crate) fn is_collapsed(&self, path: &str) -> bool {
        self.collapsed.contains(path)
    }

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

    /// As [`Self::collapse`] for each file in turn, with a few rebuilds of the
    /// diff rather than one a file. A rebuild keeps the view where it is only by
    /// what is at its top, so the files that can be there change one at a time,
    /// between the files above them and the files below them. The Kit tells the
    /// line nearest the top and not the row: that can also be any file beside it
    /// that shows no line, and the file after takes the place of one that closes.
    /// `changes` are in the order of the files. `placed_next` says that the
    /// caller goes on to [`Self::bring_to_top`], so only the heights of the rows
    /// above the place it goes to have to be kept.
    pub(crate) fn collapse_many<T: 'static>(
        &mut self,
        changes: &[(usize, bool)],
        placed_next: bool,
        cx: &mut Context<T>,
    ) {
        let changes: Vec<(usize, bool)> = changes
            .iter()
            .copied()
            .filter(|(index, collapsed)| {
                self.files
                    .get(*index)
                    .is_some_and(|file| self.collapsed.contains(&file.path) != *collapsed)
            })
            .collect();
        if placed_next {
            let place = self.file.saturating_sub(1)..=self.file;
            self.collapse_around(&changes, &[place.clone(), place], cx);
            return;
        }
        let (closing, opening): (Vec<_>, Vec<_>) =
            changes.into_iter().partition(|(_, collapsed)| *collapsed);
        if !closing.is_empty() {
            self.collapse_around(&closing, &self.may_be_at_top(cx), cx);
        }
        if !opening.is_empty() {
            self.open_around_top(&opening, &self.may_be_at_top(cx), cx);
        }
    }

    fn collapse_around<T: 'static>(
        &mut self,
        changes: &[(usize, bool)],
        at_top: &[RangeInclusive<usize>; 2],
        cx: &mut Context<T>,
    ) {
        let together = |a: usize, b: usize| {
            !at_top
                .iter()
                .any(|top| a <= *top.end() && *top.start() <= b)
        };
        for run in changes.chunk_by(|(a, _), (b, _)| together(*a, *b)) {
            self.collapse_run(run, cx);
        }
    }

    fn may_be_at_top(&self, cx: &App) -> [RangeInclusive<usize>; 2] {
        let shows_no_line =
            |file: &&ReadFile| !file.has_text || self.collapsed.contains(&file.path);
        [DiffSide::Modified, DiffSide::Original].map(|side| {
            let line = self.diff.read(cx).top_visible_line(side);
            let near = line
                .and_then(|line| self.index_of(line.path()))
                .unwrap_or(0);
            let before = self.files[..near.min(self.files.len())]
                .iter()
                .rev()
                .take_while(shows_no_line)
                .count();
            let after = self
                .files
                .iter()
                .skip(near + 1)
                .take_while(shows_no_line)
                .count();
            near - before..=near + after + 1
        })
    }

    /// Many files in a row that show no line can all be the one at the top, so
    /// which it is gets searched for: one file opened alone never moves the view,
    /// and its lines are then above the top or they are not. The last file is
    /// never asked, as a file at the top moves to its first line only once
    /// another changes after it.
    fn open_around_top<T: 'static>(
        &mut self,
        changes: &[(usize, bool)],
        at_top: &[RangeInclusive<usize>; 2],
        cx: &mut Context<T>,
    ) {
        let Some(last) = changes.len().checked_sub(1) else {
            return;
        };
        let start = *at_top[0].start().min(at_top[1].start());
        let end = *at_top[0].end().max(at_top[1].end());
        // Every change before `low` is above the file at the top and every one after
        // `high` is below it. The one at `high` can be at the top only if it has been
        // opened or is the last: a file past `end` is not, and the one at it is open.
        let mut high = changes.partition_point(|(index, _)| *index < end).min(last);
        let mut low = changes
            .partition_point(|(index, _)| *index < start)
            .min(high);
        while low < high {
            let middle = low.midpoint(high);
            let asked = (middle..high).chain((low..middle).rev()).find(|change| {
                let document = &self.files[changes[*change].0].document;
                document.additions() + document.deletions() > 0
            });
            let Some(asked) = asked else {
                for change in changes[low..high].chunks(1) {
                    self.collapse_run(change, cx);
                }
                low = high;
                break;
            };
            self.collapse_run(&changes[asked..=asked], cx);
            if self.has_lines_above_top_from(changes[asked].0, cx) {
                low = asked + 1;
            } else {
                high = asked;
            }
        }
        self.collapse_run(&changes[..low], cx);
        self.collapse_run(&changes[high..], cx);
    }

    /// Whether a line of `file` or of one after it is above the top of the view.
    /// Only right after a rebuild: no row is measured then, and the Kit's nearest
    /// line is the last one above the top.
    fn has_lines_above_top_from(&self, file: usize, cx: &App) -> bool {
        let diff = self.diff.read(cx);
        [DiffSide::Modified, DiffSide::Original]
            .into_iter()
            .filter_map(|side| diff.top_visible_line(side))
            .filter_map(|line| self.index_of(line.path()))
            .any(|above| above >= file)
    }

    fn collapse_run<T: 'static>(&mut self, run: &[(usize, bool)], cx: &mut Context<T>) {
        for (index, collapsed) in run {
            let path = &self.files[*index].path;
            if *collapsed {
                self.collapsed.insert(path.clone());
            } else {
                self.collapsed.remove(path);
            }
        }
        self.apply_collapsed(cx);
    }

    pub(crate) fn note_toggled(&mut self, path: &str, collapsed: bool) {
        if collapsed {
            self.collapsed.insert(path.to_owned());
        } else {
            self.collapsed.remove(path);
        }
    }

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
        #[cfg(test)]
        self.rebuilds.set(
            self.rebuilds.get() + usize::from(!close.is_empty()) + usize::from(!open.is_empty()),
        );
        if !close.is_empty() {
            self.diff
                .update(cx, |state, cx| state.set_files_collapsed(close, true, cx));
        }
        if !open.is_empty() {
            self.diff
                .update(cx, |state, cx| state.set_files_collapsed(open, false, cx));
        }
    }

    /// The Kit resets the scroll and the line selection on every `set_files`, keeps
    /// only the collapsed files it still has, and colours files again from the
    /// first one. So the files are handed over as seldom as the layout allows, and
    /// every hand-over goes through [`ReadingScroll::show`].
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
        self.opened.clear();
        self.open_kept(cx);
        self.bring_to_top(cx);
        if let Some(range) = selection {
            self.diff
                .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        }
        true
    }

    /// Puts each file in the place of the one at its index, at the same path.
    fn put(&mut self, files: Vec<(usize, ReadFile)>) -> bool {
        let mut put = false;
        for (index, file) in files {
            if let Some(slot) = self.files.get_mut(index)
                && slot.path == file.path
            {
                *slot = file;
                put = true;
            }
        }
        put
    }

    pub(crate) fn replace_file<T: 'static>(
        &mut self,
        index: usize,
        file: ReadFile,
        cx: &mut Context<T>,
    ) {
        if !self.put(vec![(index, file)]) {
            return;
        }
        if self.file == index {
            let changes = self.changes_in(index);
            self.change = self.change.min(changes.saturating_sub(1));
        }
        match self.held {
            Held::Everything => {
                // A file with no lines yet can be at the top, above one that has
                // them: its header is then what keeps the view where it is.
                // The line named is one put in, so at the end of a run of lines
                // taken out it is the next file's: the run is then asked.
                let at_top =
                    |line: &DiffLinePosition| self.index_of(line.path()) == Some(self.file);
                let top = self.line_to_stay_at(cx).filter(at_top).or_else(|| {
                    let diff = self.diff.read(cx);
                    diff.top_visible_line(DiffSide::Original).filter(at_top)
                });
                self.hand_over_again(top, cx);
            }
            Held::One(_) | Held::Nothing => {
                self.held = Held::Nothing;
                self.show(self.layout, cx);
            }
        }
    }

    /// Shows other versions of files, all handed over at once, with `change`
    /// the current one of the selected file. The view goes to `top`, or without
    /// one to where the selected file is being read.
    pub(crate) fn exchange_files<T: 'static>(
        &mut self,
        files: Vec<(usize, ReadFile)>,
        change: usize,
        top: Option<DiffLinePosition>,
        cx: &mut Context<T>,
    ) {
        if !self.put(files) {
            return;
        }
        self.select(self.file, change, self.at_header);
        if self.held == Held::Nothing {
            self.show(self.layout, cx);
        } else {
            self.hand_over_again(top, cx);
        }
    }

    /// The first line of code in view. Headers and folds are not lines, so it
    /// can be in a file after the one at the top.
    pub(crate) fn top_line(&self, cx: &App) -> Option<DiffLinePosition> {
        let diff = self.diff.read(cx);
        diff.top_visible_line(DiffSide::Modified)
            .or_else(|| diff.top_visible_line(DiffSide::Original))
    }

    /// What the diff names as the top line of each side.
    pub(crate) fn top_lines(&self, cx: &App) -> TopLines {
        let diff = self.diff.read(cx);
        [DiffSide::Modified, DiffSide::Original].map(|side| diff.top_visible_line(side))
    }

    /// Whether the pinned header covers the diff here. The Kit finds the text
    /// under it all the same.
    pub(crate) fn is_under_the_header(&self, at: gpui_kit::Point<Pixels>) -> bool {
        self.pinned_to.is_some_and(|bottom| at.y < bottom)
    }

    #[cfg(test)]
    pub(crate) fn pinned_to(&self) -> Option<Pixels> {
        self.pinned_to
    }

    /// The line that was asked for, while the view is where that put it.
    pub(crate) fn line_put_at_top(&self, cx: &App) -> Option<DiffLinePosition> {
        let placed = self.placed.as_ref()?;
        let is_there = placed.top.is_some() && placed.top == self.top_line(cx);
        is_there.then(|| placed.line.clone())
    }

    /// For a clicked header: if the file's own row is above the viewport or
    /// already scrolled out of the list, the click was on the pinned copy.
    pub(crate) fn header_is_pinned(&self, path: &str) -> bool {
        self.out_of_view.get(path).is_none_or(|share| *share > 0.)
    }

    /// How many rows of this file the header pinned over them covers, beginning
    /// with the one the diff names as the top one.
    pub(crate) fn covered_rows(&self, path: &str, cx: &App) -> usize {
        let share = self.out_of_view.get(path).copied().unwrap_or(1.);
        (share * rows_under_the_header(cx)).round() as usize
    }

    /// The line to scroll to for the view to stay where it is. Before a line
    /// put in place is drawn the diff does not know what is at the top. A line
    /// in a file closed since is not gone back to: that would open the file.
    fn line_to_stay_at(&self, cx: &App) -> Option<DiffLinePosition> {
        let top = self.top_line(cx);
        let placed = self.placed.as_ref().filter(|placed| {
            self.draws_file_of(&placed.line) && (placed.top.is_none() || placed.top == top)
        });
        placed.map(|placed| placed.line.clone()).or(top)
    }

    fn place_line<T: 'static>(&mut self, line: DiffLinePosition, cx: &mut Context<T>) {
        self.placed = Some(Placed {
            line: line.clone(),
            top: None,
        });
        self.diff
            .update(cx, |state, cx| state.scroll_to_line(line, cx));
    }

    fn hand_over_again<T: 'static>(&mut self, top: Option<DiffLinePosition>, cx: &mut Context<T>) {
        let selection = self.diff.read(cx).selected_lines();
        let documents: Vec<DiffFile> = self
            .files
            .iter()
            .enumerate()
            .filter(|(index, _)| self.holds(*index))
            .map(|(_, file)| file.document.clone())
            .collect();
        self.diff
            .update(cx, |state, cx| state.set_files(documents, cx));
        self.apply_collapsed(cx);
        self.opened.clear();
        self.open_kept(cx);
        match top {
            Some(top) => self.place_line(top, cx),
            None => self.bring_to_top(cx),
        }
        if let Some(range) = selection {
            self.diff
                .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        }
    }

    /// Hands over the lines with a card on them that the diff folds by default,
    /// to be opened whenever the files are handed over (which folds them again).
    pub(crate) fn set_kept_open(&mut self, lines: Vec<DiffLinePosition>) {
        self.kept_open = lines;
    }

    pub(crate) fn kept_open(&self) -> &[DiffLinePosition] {
        &self.kept_open
    }

    /// As [`Self::set_kept_open`], and opens the new ones now, keeping the
    /// line at the top of the view where it is.
    pub(crate) fn keep_open<T: 'static>(
        &mut self,
        lines: Vec<DiffLinePosition>,
        cx: &mut Context<T>,
    ) {
        self.kept_open = lines;
        if self.held == Held::Nothing
            || self
                .kept_open
                .iter()
                .all(|line| self.opened.contains(line) || !self.draws_file_of(line))
        {
            return;
        }
        let top = self.line_to_stay_at(cx);
        self.open_kept(cx);
        if let Some(top) = top {
            self.place_line(top, cx);
        }
    }

    fn draws_file_of(&self, line: &DiffLinePosition) -> bool {
        let path = line.path().as_str();
        if self.collapsed.contains(path) {
            return false;
        }
        match self.held {
            Held::Nothing => false,
            Held::Everything => self.by_path.contains_key(path),
            Held::One(index) => self.files.get(index).is_some_and(|file| file.path == path),
        }
    }

    /// The Kit opens a fold only by scrolling to a line in it, so the caller
    /// scrolls to where it wants to be afterwards.
    fn open_kept<T: 'static>(&mut self, cx: &mut Context<T>) {
        let opening: Vec<DiffLinePosition> = self
            .kept_open
            .iter()
            .filter(|line| !self.opened.contains(line) && self.draws_file_of(line))
            .cloned()
            .collect();
        for line in opening {
            self.diff
                .update(cx, |state, cx| state.scroll_to_line(line.clone(), cx));
            self.opened.push(line);
        }
    }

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
            Some(line) => self.place_line(line, cx),
            None => {
                self.placed = None;
                self.diff
                    .update(cx, |state, cx| state.scroll_to_file(&path, cx));
            }
        }
    }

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
        self.placed = None;
        self.diff
            .update(cx, |state, cx| state.scroll_to_file(path, cx));
    }

    /// The Kit opens the line's file if it is collapsed, which the caller has
    /// done before, so that it is known to be open.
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
        self.place_line(line, cx);
    }

    fn holds(&self, index: usize) -> bool {
        match self.held {
            Held::Nothing => false,
            Held::Everything => index < self.files.len(),
            Held::One(held) => held == index,
        }
    }

    pub(crate) fn sentinels(&self) -> Sentinels {
        Sentinels {
            frame: Rc::clone(&self.frame),
            wanted: Rc::clone(&self.wanted),
        }
    }

    /// Whether the line was put in place again, so that where the last frame had
    /// it says nothing of what is being read.
    fn place_after_first_frames<T: 'static>(&mut self, cx: &mut Context<T>) -> bool {
        let is_drawn = {
            let frame = self.frame.borrow();
            (frame.viewport_top.is_some() || frame.pinned_to.is_some()) && !frame.is_pinned_too_tall
        };
        if self.first_frames >= FIRST_FRAMES || !is_drawn {
            return false;
        }
        self.first_frames += 1;
        if self.frame.borrow().pinned_to.is_none() {
            return false;
        }
        let top = self.top_line(cx);
        let Some(line) = self
            .placed
            .as_ref()
            .filter(|placed| placed.top.is_none() || placed.top == top)
            .map(|placed| placed.line.clone())
        else {
            return false;
        };
        self.landing = self
            .index_of(line.path())
            .map(|file| Landing { file, frames: 0 });
        self.place_line(line, cx);
        cx.notify();
        true
    }

    pub fn settle<T: 'static>(&mut self, cx: &mut Context<T>) -> Settled {
        let placing = self.place_after_first_frames(cx);
        if !placing
            && self
                .placed
                .as_ref()
                .is_some_and(|placed| placed.top.is_none())
        {
            let top = self.top_line(cx);
            if let Some(placed) = &mut self.placed {
                placed.top = top;
            }
        }
        let frame = std::mem::take(&mut *self.frame.borrow_mut());
        self.pinned_to = frame.pinned_to;
        if let Some(top) = frame.viewport_top {
            let share = |y: Pixels| ((top - y) / frame.header_height).clamp(0., 1.);
            let headers = frame.headers.iter();
            self.out_of_view = headers.map(|(path, y)| (path.clone(), share(*y))).collect();
        }
        self.wanted.borrow_mut().take_if(|request| {
            request.frames = request.frames.saturating_sub(1);
            request.frames == 0
        });
        let mut settled = Settled {
            cursor: frame.cursor.map(|line| line.is_clear_of(frame.pinned_to)),
            composer: frame
                .composer
                .map(|composer| composer.is_clear_of(frame.pinned_to)),
            is_card_drawn: frame.is_card_drawn,
            reply: frame.reply,
            ..Settled::default()
        };
        if !placing {
            for (path, visible) in &frame.ends {
                if *visible {
                    self.ended.insert(path.clone());
                }
            }
            settled.ends = frame.ends;
        }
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
        if placing {
            return settled;
        }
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

#[derive(Clone)]
pub(crate) struct Sentinels {
    frame: Rc<RefCell<Frame>>,
    wanted: Rc<RefCell<Option<Request>>>,
}

impl Sentinels {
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
                let mut frame = frame.borrow_mut();
                let clip = window.content_mask().bounds;
                if clip.size.height < bounds.size.height * 3. {
                    frame.pinned_to = Some(clip.bottom());
                    frame.is_pinned_too_tall = clip.size.height > pinned_header(window) * 2.;
                    return;
                }
                frame.viewport_top = Some(window.content_mask().bounds.top());
                frame.header_slack = header_slack(window);
                frame.header_height = bounds.size.height;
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

    pub(crate) fn cursor_sentinel(&self) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let viewport = window.content_mask().bounds;
                let mut frame = frame.borrow_mut();
                frame.viewport_top = Some(viewport.top());
                frame.cursor = Some(InView::of(bounds, viewport));
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    pub(crate) fn composer_sentinel(&self) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        self.brought_into_view(Wanted::Composer, move |bounds, window| {
            let viewport = window.content_mask().bounds;
            frame.borrow_mut().composer = Some(InView::of(bounds, viewport));
        })
    }

    pub(crate) fn card_sentinel(&self) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        self.brought_into_view(Wanted::Card, move |_, _| {
            frame.borrow_mut().is_card_drawn = true;
        })
    }

    pub(crate) fn reply_sentinel(&self) -> gpui_kit::AnyElement {
        let frame = Rc::clone(&self.frame);
        self.brought_into_view(Wanted::Reply, move |bounds, window| {
            let viewport = window.content_mask().bounds;
            let seen = if bounds.top() < viewport.top() + pinned_header(window) {
                Seen::CutAbove
            } else if bounds.bottom() > viewport.bottom() {
                Seen::CutBelow
            } else {
                Seen::Whole
            };
            frame.borrow_mut().reply = Some(seen);
        })
    }

    /// Fills a folded thread's card.
    pub(crate) fn folded_sentinel(&self, thread: &str) -> gpui_kit::AnyElement {
        self.brought_into_view(Wanted::Folded(thread.to_owned()), |_, _| {})
    }

    /// The list that draws the diff scrolls to what one of its rows asks for
    /// while it is laid out.
    fn brought_into_view(
        &self,
        what: Wanted,
        painted: impl FnOnce(Bounds<Pixels>, &Window) + 'static,
    ) -> gpui_kit::AnyElement {
        let wanted = Rc::clone(&self.wanted);
        canvas(
            {
                let (wanted, what) = (Rc::clone(&wanted), what.clone());
                move |bounds, window, _| {
                    if wanted
                        .borrow()
                        .as_ref()
                        .is_some_and(|request| request.what == what)
                    {
                        let mut asked = bounds;
                        if matches!(what, Wanted::Folded(_)) {
                            // The pinned file header covers the top.
                            let header = pinned_header(window);
                            asked.origin.y -= header;
                            asked.size.height += header;
                        }
                        if matches!(what, Wanted::Card) {
                            // Of one taller than the view, the top is read first.
                            let view = window.content_mask().bounds.size.height;
                            asked.size.height = asked.size.height.min(view - pinned_header(window));
                        }
                        window.request_autoscroll(asked);
                    }
                }
            },
            move |bounds, (), window, _| {
                painted(bounds, window);
                wanted.borrow_mut().take_if(|request| request.what == what);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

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

const END_MARKER: &str = "proofread-diff-end/";

pub(crate) fn end_marker_id(path: &str) -> ElementId {
    ElementId::Name(format!("{END_MARKER}{path}").into())
}

pub(crate) fn end_path(id: &ElementId) -> Option<String> {
    match id {
        ElementId::Name(name) => name.strip_prefix(END_MARKER).map(str::to_owned),
        _ => None,
    }
}

/// `space` is the room kept under the last file of a continuous scroll, so that
/// file can reach the top and its last line can leave it.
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
        // It fills the padding the diff gives an annotation, so the gap runs
        // edge to edge.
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
                .bg(theme.background)
                .child(sentinel),
        )
        .children(space.map(|(height, words)| {
            div()
                .id("proofread-review-end")
                .role(Role::Label)
                .test_support()
                .aria_label(words)
                .h(height)
                .px_1()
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
                .px(proofread_theme::INSET)
                .py_3()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(words)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::diff::Diff;
    use gpui_kit::{AppContext as _, Render, TestAppContext, VisualTestContext};

    const FILES: usize = 9;
    const TEXTLESS: usize = 7;
    const PANE_WIDTH: Pixels = px(400.); // house-lint: allow raw-px a pane of a fixed size
    const PANE_HEIGHT: Pixels = px(200.); // house-lint: allow raw-px a pane of a fixed size
    const HEADER: Pixels = px(24.); // house-lint: allow raw-px a header of a fixed height

    struct Reading {
        one_by_one: ReadingScroll,
        together: ReadingScroll,
    }

    impl Render for Reading {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let drawn = |scroll: &ReadingScroll| {
                let sentinels = scroll.sentinels();
                div().w(PANE_WIDTH).h(PANE_HEIGHT).child(
                    Diff::new(&scroll.diff)
                        .sticky_header(true)
                        .render_header(move |file, _, _| {
                            div()
                                .relative()
                                .h(HEADER)
                                .w_full()
                                .child(sentinels.header_sentinel(file.path()))
                                .into_any_element()
                        })
                        .size_full(),
                )
            };
            div()
                .child(drawn(&self.one_by_one))
                .child(drawn(&self.together))
        }
    }

    fn path(file: usize) -> String {
        format!("{file}.txt")
    }

    /// Files of one to eight rows; every third only adds or only takes away
    /// lines, so a side has no line in it, and one has no text at all.
    fn files() -> Vec<ReadFile> {
        (0..FILES)
            .map(|file| {
                if file == TEXTLESS {
                    unread(file)
                } else {
                    read(file)
                }
            })
            .collect()
    }

    fn side_with_lines(file: usize) -> DiffSide {
        if file % 3 == 2 {
            DiffSide::Original
        } else {
            DiffSide::Modified
        }
    }

    fn read(file: usize) -> ReadFile {
        let path = path(file);
        let lines = file % 8 + 1;
        let (removed, added) = match file % 3 {
            0 => (lines, lines),
            1 => (0, lines),
            _ => (lines, 0),
        };
        let range = |count: usize| format!("{},{count}", usize::from(count > 0));
        let patch = format!(
            "--- a/{path}\n+++ b/{path}\n@@ -{} +{} @@\n{}{}",
            range(removed),
            range(added),
            "-old\n".repeat(removed),
            "+new\n".repeat(added)
        );
        let first = DiffLinePosition::new(path.clone(), side_with_lines(file), 1);
        ReadFile {
            document: crate::presentation::parse_for_display(&path, &patch).expect("a patch"),
            path,
            has_text: true,
            changes: vec![Some(first)],
        }
    }

    fn unread(file: usize) -> ReadFile {
        let path = path(file);
        let patch = format!("diff --git a/{path} b/{path}\n# Not read yet\n");
        ReadFile {
            document: crate::presentation::parse_for_display(&path, &patch).expect("a patch"),
            path,
            has_text: false,
            changes: Vec::new(),
        }
    }

    fn draw(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
    }

    #[derive(Debug, PartialEq)]
    struct Place {
        collapsed: Vec<bool>,
        top: [Option<DiffLinePosition>; 2],
        headers: Vec<(String, Pixels)>,
    }

    fn place(scroll: &ReadingScroll, cx: &App) -> Place {
        let diff = scroll.diff.read(cx);
        let frame = scroll.frame.borrow();
        let viewport_top = frame.viewport_top.unwrap_or_default();
        Place {
            collapsed: (0..FILES)
                .map(|file| diff.is_file_collapsed(&path(file)))
                .collect(),
            top: [DiffSide::Modified, DiffSide::Original].map(|side| diff.top_visible_line(side)),
            headers: frame
                .headers
                .iter()
                .map(|(path, y)| (path.clone(), *y - viewport_top))
                .collect(),
        }
    }

    fn unread_panes(cx: &mut Context<Reading>) -> Reading {
        let mut scroll = || {
            let diff = cx.new(|cx| DiffState::new(Vec::<DiffFile>::new(), cx));
            ReadingScroll::new(diff)
        };
        Reading {
            one_by_one: scroll(),
            together: scroll(),
        }
    }

    #[gpui_kit::test]
    fn the_first_line_gone_to_lands_where_it_would_once_the_diff_was_drawn(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::component::init);
        let line = DiffLinePosition::new(path(0), DiffSide::Modified, 30);
        // Gone to before the window draws anything.
        let (reading, cx) = cx.add_window_view(|_, cx| {
            let mut reading = unread_panes(cx);
            let mut held = files();
            let patch = format!(
                "--- a/{0}\n+++ b/{0}\n@@ -0,0 +1,60 @@\n{1}",
                path(0),
                "+new\n".repeat(60)
            );
            held[0].document =
                crate::presentation::parse_for_display(&path(0), &patch).expect("a patch");
            reading.together.load(held);
            reading.together.select(0, 0, true);
            reading.together.show(Layout::Continuous, cx);
            reading.together.bring_line_to_top(line.clone(), cx);
            reading
        });
        let top = |cx: &mut VisualTestContext| {
            for _ in 0..3 {
                draw(cx);
                reading.update(cx, |reading, cx| {
                    reading.together.settle(cx);
                });
            }
            reading.read_with(cx, |reading, cx| reading.together.top_line(cx))
        };
        let first = top(cx);
        assert!(
            first.as_ref().is_some_and(|top| top.line() < line.line()),
            "the rows above it are under the header, not the line: {first:?}"
        );
        reading.update(cx, |reading, cx| {
            reading.together.bring_line_to_top(line.clone(), cx);
            cx.notify();
        });
        assert_eq!(first, top(cx));
    }

    #[gpui_kit::test]
    fn a_file_filled_below_a_file_with_no_lines_does_not_move_the_view(cx: &mut TestAppContext) {
        cx.update(gpui_kit::component::init);
        let (reading, cx) = cx.add_window_view(|_, cx| unread_panes(cx));
        reading.update(cx, |reading, cx| {
            let mut held = files();
            held[4] = unread(4);
            held[8] = unread(8);
            reading.together.load(held);
            reading.together.select(4, 0, true);
            reading.together.show(Layout::Continuous, cx);
            cx.notify();
        });
        draw(cx);
        let below = DiffLinePosition::new(path(5), DiffSide::Original, 1);
        let top = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let state = reading.read(cx).together.diff.read(cx);
                state.top_visible_line(DiffSide::Original)
            })
        };
        assert_eq!(top(cx), Some(below.clone()), "the next file is in view");
        reading.update(cx, |reading, cx| {
            let filled = files().swap_remove(8);
            reading.together.replace_file(8, filled, cx);
            cx.notify();
        });
        draw(cx);
        reading.update(cx, |reading, cx| {
            let filled = files().swap_remove(4);
            reading.together.replace_file(4, filled, cx);
            cx.notify();
        });
        draw(cx);
        assert_eq!(
            cx.update(|_, cx| {
                let state = reading.read(cx).together.diff.read(cx);
                state.top_visible_line(DiffSide::Modified)
            }),
            Some(DiffLinePosition::new(path(4), DiffSide::Modified, 1)),
            "the file that was at the top still is, now with its lines"
        );
    }

    #[gpui_kit::test]
    fn files_filled_one_after_another_leave_the_change_gone_to_where_it_is(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::component::init);
        let (reading, cx) = cx.add_window_view(|_, cx| unread_panes(cx));
        let long = {
            let (path, lines) = (path(4), 60);
            let patch = format!(
                "--- a/{path}\n+++ b/{path}\n@@ -1,{lines} +1,{lines} @@\n{}{}",
                "-old\n".repeat(lines),
                "+new\n".repeat(lines)
            );
            ReadFile {
                document: crate::presentation::parse_for_display(&path, &patch).expect("a patch"),
                has_text: true,
                changes: vec![Some(DiffLinePosition::new(
                    path.clone(),
                    DiffSide::Modified,
                    30,
                ))],
                path,
            }
        };
        reading.update(cx, |reading, cx| {
            let mut held = files();
            for file in [0, 1, 3, 5, 8] {
                held[file] = unread(file);
            }
            held[4] = long;
            reading.together.load(held);
            reading.together.select(4, 0, false);
            reading.together.show(Layout::Continuous, cx);
            reading.together.bring_to_top(cx);
            cx.notify();
        });
        let top = |cx: &mut VisualTestContext| {
            draw(cx);
            reading.update(cx, |reading, cx| {
                reading.together.settle(cx);
                reading.together.top_line(cx)
            })
        };
        let fill = |file: usize, cx: &mut VisualTestContext| {
            reading.update(cx, |reading, cx| {
                let filled = files().swap_remove(file);
                reading.together.replace_file(file, filled, cx);
                cx.notify();
            });
        };
        let gone_to = top(cx);
        assert!(gone_to.is_some());
        fill(8, cx);
        assert_eq!(top(cx), gone_to);
        fill(0, cx);
        fill(5, cx);
        assert_eq!(top(cx), gone_to, "two are filled before a frame is drawn");

        let read_to = DiffLinePosition::new(path(4), DiffSide::Modified, 45);
        reading.update(cx, |reading, cx| {
            let diff = reading.together.diff.clone();
            diff.update(cx, |diff, cx| diff.scroll_to_line(read_to, cx));
            cx.notify();
        });
        assert_ne!(top(cx), gone_to);
        fill(1, cx);
        let kept = top(cx);
        assert_ne!(kept, gone_to, "a reader who moved on is not taken back");
        fill(3, cx);
        assert_eq!(top(cx), kept);

        reading.update(cx, |reading, cx| {
            reading.together.bring_to_top(cx);
            reading.together.collapse(&path(4), true, cx);
        });
        fill(1, cx);
        draw(cx);
        assert!(
            cx.update(|_, cx| {
                let diff = reading.read(cx).together.diff.read(cx);
                diff.is_file_collapsed(&path(4))
            }),
            "a file closed since the reader went to its change stays closed"
        );
    }

    #[gpui_kit::test]
    fn a_file_filled_while_a_removed_file_is_read_does_not_go_back_to_its_start(
        cx: &mut TestAppContext,
    ) {
        // The file after it only adds lines, and the one before only removes them.
        const REMOVED: usize = 3;
        cx.update(gpui_kit::component::init);
        // No line put in is in view in the middle of the file, so the diff names
        // one above it; at its end it names one below.
        for (read_to, named_in) in [(30, 1), (60, 4)] {
            let (reading, cx) = cx.add_window_view(|_, cx| unread_panes(cx));
            reading.update(cx, |reading, cx| {
                let mut held = files();
                let patch = format!(
                    "--- a/{0}\n+++ b/{0}\n@@ -1,60 +0,0 @@\n{1}",
                    path(REMOVED),
                    "-old\n".repeat(60)
                );
                held[REMOVED].document =
                    crate::presentation::parse_for_display(&path(REMOVED), &patch)
                        .expect("a patch");
                held[8] = unread(8);
                reading.together.load(held);
                reading.together.select(REMOVED, 0, true);
                reading.together.show(Layout::Continuous, cx);
                let line = DiffLinePosition::new(path(REMOVED), DiffSide::Original, read_to);
                let diff = reading.together.diff.clone();
                diff.update(cx, |diff, cx| diff.scroll_to_line(line, cx));
                cx.notify();
            });
            draw(cx);
            reading.update(cx, |reading, cx| {
                let named = reading.together.top_line(cx).expect("a line is named");
                assert_eq!(named.path().as_ref(), path(named_in), "read to {read_to}");
                let filled = files().swap_remove(8);
                reading.together.replace_file(8, filled, cx);
                cx.notify();
            });
            draw(cx);
            let top = cx.update(|_, cx| {
                let diff = reading.read(cx).together.diff.read(cx);
                diff.top_visible_line(DiffSide::Original)
            });
            assert!(
                top.as_ref().is_some_and(|top| {
                    top.path().as_ref() == path(REMOVED) && top.line() + 10 > read_to
                }),
                "read to {read_to}, and now at {top:?}"
            );
        }
    }

    /// Files numbered `collapsed` are, `top` is at the top of both panes, `line`
    /// lines in if it is given and `scrolled` further, when `changes` are made.
    #[derive(Debug)]
    struct Round {
        collapsed: Vec<usize>,
        top: usize,
        line: Option<usize>,
        scrolled: f32,
        changes: Vec<(usize, bool)>,
        placed_next: bool,
    }

    fn assert_the_same_view(
        round: &Round,
        reading: &Entity<Reading>,
        cx: &mut VisualTestContext,
    ) -> bool {
        let Round { top, changes, .. } = round;
        reading.update(cx, |reading, cx| {
            *reading = unread_panes(cx);
            for scroll in [&mut reading.one_by_one, &mut reading.together] {
                scroll.load(files());
                for file in &round.collapsed {
                    scroll.note_toggled(&path(*file), true);
                }
                scroll.show(Layout::Continuous, cx);
            }
            cx.notify();
        });
        draw(cx);
        reading.update(cx, |reading, cx| {
            for scroll in [&mut reading.one_by_one, &mut reading.together] {
                scroll.select(*top, 0, true);
                scroll.bring_to_top(cx);
                if let Some(line) = round.line {
                    let line = DiffLinePosition::new(path(*top), side_with_lines(*top), line);
                    scroll
                        .diff
                        .update(cx, |diff, cx| diff.scroll_to_line(line, cx));
                }
            }
            cx.notify();
        });
        draw(cx);
        if round.scrolled > 0. {
            for pane in [PANE_HEIGHT * 0.5, PANE_HEIGHT * 1.5] {
                cx.simulate_event(gpui_kit::ScrollEvent {
                    position: gpui_kit::point(HEADER, pane),
                    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        Pixels::ZERO,
                        -Pixels::from(round.scrolled),
                    )),
                    ..Default::default()
                });
            }
            draw(cx);
        }
        reading.update(cx, |reading, cx| {
            // Those that close come first, as together.
            let mut in_turn = changes.clone();
            if !round.placed_next {
                in_turn.sort_by_key(|(_, collapsed)| !collapsed);
            }
            for (file, collapsed) in in_turn {
                reading.one_by_one.collapse(&path(file), collapsed, cx);
            }
            reading
                .together
                .collapse_many(changes, round.placed_next, cx);
            if round.placed_next {
                for scroll in [&mut reading.one_by_one, &mut reading.together] {
                    scroll.select(*top, 0, round.line.is_none());
                    scroll.bring_to_top(cx);
                }
            }
            cx.notify();
        });
        draw(cx);
        reading.update(cx, |reading, cx| {
            for scroll in [&reading.one_by_one, &reading.together] {
                *scroll.frame.borrow_mut() = Frame::default();
            }
            cx.notify();
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|_, cx| {
            let reading = reading.read(cx);
            assert_eq!(
                place(&reading.together, cx),
                place(&reading.one_by_one, cx),
                "{round:?}"
            );
            !reading.together.frame.borrow().headers.is_empty()
        })
    }

    #[gpui_kit::test]
    fn files_collapsed_together_leave_the_view_where_one_by_one_does(cx: &mut TestAppContext) {
        cx.update(gpui_kit::component::init);
        let (reading, cx) = cx.add_window_view(|_, cx| unread_panes(cx));
        let mut seed = 7_u64;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        let mut with_headers = 0;
        for round in 0..240 {
            // Half of them only open, most of the files being collapsed.
            let opening = round % 2 == 1;
            let collapsed: Vec<usize> = (0..FILES)
                .filter(|_| if opening { next(6) > 0 } else { next(3) == 0 })
                .collect();
            let top = next(FILES);
            let line = next(top % 8 + 1) + 1;
            let in_the_file = next(3) > 0 && top != TEXTLESS && !collapsed.contains(&top);
            let changes: Vec<(usize, bool)> = (0..FILES)
                .map(|file| (file, next(4)))
                .filter(|(_, kind)| *kind > 0)
                .map(|(file, kind)| (file, !opening && kind > 1))
                .collect();
            let round = Round {
                collapsed,
                top,
                line: in_the_file.then_some(line),
                scrolled: if next(2) == 0 { 0. } else { next(60) as f32 },
                changes,
                placed_next: next(3) == 0,
            };
            with_headers += usize::from(assert_the_same_view(&round, &reading, cx));
        }
        // A file longer than the pane can hide every header.
        assert!(with_headers > 160, "{with_headers} rounds placed a header");
    }

    #[gpui_kit::test]
    fn a_long_run_of_files_around_the_top_changes_in_a_few_rebuilds(cx: &mut TestAppContext) {
        const MANY: usize = 150;
        cx.update(gpui_kit::component::init);
        let (reading, cx) = cx.add_window_view(|_, cx| unread_panes(cx));
        let mut rebuilds = |unread_yet: bool, collapsed: bool, placed_next: bool, other: usize| {
            let goes = |file: usize| if file < other { collapsed } else { !collapsed };
            reading.update(cx, |reading, cx| {
                *reading = unread_panes(cx);
                let scroll = &mut reading.together;
                scroll.load(
                    (0..MANY)
                        .map(|file| if unread_yet { unread(file) } else { read(file) })
                        .collect(),
                );
                for file in 0..MANY {
                    scroll.note_toggled(&path(file), !goes(file));
                }
                scroll.select(MANY / 2, 0, true);
                scroll.show(Layout::Continuous, cx);
                cx.notify();
            });
            draw(cx);
            reading.update(cx, |reading, cx| {
                let changes: Vec<_> = (0..MANY).map(|file| (file, goes(file))).collect();
                let before = reading.together.rebuilds.get();
                reading.together.collapse_many(&changes, placed_next, cx);
                reading.together.rebuilds.get() - before
            })
        };
        let opened = rebuilds(false, false, false, MANY);
        assert!(opened <= 12, "{opened} rebuilds to open files side by side");
        let mixed = rebuilds(false, false, false, MANY - 1);
        assert!(mixed <= 13, "{mixed} rebuilds when another file closes");
        let restored = rebuilds(true, true, true, MANY);
        assert!(restored <= 4, "{restored} rebuilds to restore a review");
    }
}
