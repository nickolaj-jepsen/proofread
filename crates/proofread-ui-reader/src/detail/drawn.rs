use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::diff::{DiffGutterMarker, DiffLinePosition, DiffSide};
use gpui_kit::{ElementId, SharedString};

use super::{ANCHOR, ANCHOR_EVERY, ANCHORS_PER_FILE, diff_side, side_of};
use crate::lines::{self, Folding, PatchLine};
use crate::presentation::ShownFile;

/// What every frame needs of a file's lines, worked out once: a review can hold
/// tens of thousands of lines, and the reader draws a frame for every step of a
/// scroll.
pub(super) struct DrawnFile {
    lines: Arc<[PatchLine]>,
    path: String,
    folding: Folding,
    pub(super) shown: Vec<bool>,
    pub(super) anchors: Vec<DiffGutterMarker>,
    end: Option<DiffLinePosition>,
}

impl DrawnFile {
    fn new(file: &ShownFile, folding: Folding) -> Self {
        let shown = lines::shown(&file.lines, folding);
        let path = SharedString::from(file.path.clone());
        let on_show: Vec<_> = file
            .lines
            .iter()
            .enumerate()
            .filter(|(ix, _)| shown[*ix])
            .filter_map(|(ix, line)| Some((ix, line.spot()?)))
            .collect();
        let step = (on_show.len() / ANCHORS_PER_FILE).max(ANCHOR_EVERY);
        let anchors = on_show
            .into_iter()
            .step_by(step)
            .map(|(ix, spot)| {
                DiffGutterMarker::new(
                    ElementId::Name(format!("{ANCHOR}{ix}/{path}").into()),
                    DiffLinePosition::new(path.clone(), diff_side(spot.side), spot.line),
                )
            })
            .collect();
        // With no change left the whole file is one fold, which has no line to
        // mark the end under.
        let changed = file.lines.iter().any(|line| line.is_changed());
        let end = changed
            .then(|| lines::last(&file.lines, &shown))
            .flatten()
            .map(|end| DiffLinePosition::new(path, diff_side(end.side), end.line));
        Self {
            lines: file.lines.clone(),
            path: file.path.clone(),
            folding,
            shown,
            anchors,
            end,
        }
    }

    /// The last line on show when the folds these lines are in are open too. A
    /// fold opens whole, so only one in the last fold moves the end.
    pub(super) fn end_with_open(&self, open: &[DiffLinePosition]) -> Option<DiffLinePosition> {
        let end = self.end.as_ref()?;
        let after = self.shown.iter().rposition(|shown| *shown)? + 1;
        let opened = open.iter().any(|line| {
            let side = side_of(line.side());
            line.path().as_str() == self.path
                && self.lines[after..]
                    .iter()
                    .any(|held| held.on(side) == Some(line.line()))
        });
        if !opened {
            return Some(end.clone());
        }
        let last = lines::last(&self.lines, &[])?;
        Some(DiffLinePosition::new(
            self.path.clone(),
            diff_side(last.side),
            last.line,
        ))
    }

    /// The lines are never changed in place, and holding them keeps their
    /// address from being used again: the same address is the same content.
    fn is_of(&self, file: &ShownFile, folding: Folding) -> bool {
        Arc::ptr_eq(&self.lines, &file.lines) && self.folding == folding && self.path == file.path
    }
}

struct CurrentChange {
    lines: Arc<[PatchLine]>,
    path: String,
    change: usize,
    markers: Rc<[DiffGutterMarker]>,
}

/// Each entry is checked against the file it is asked for, so nothing has to
/// say when a file or the folding changed.
#[derive(Default)]
pub(super) struct DrawnFiles {
    files: RefCell<Vec<Option<Rc<DrawnFile>>>>,
    current: RefCell<Option<CurrentChange>>,
}

impl DrawnFiles {
    pub(super) fn clear(&self) {
        self.files.borrow_mut().clear();
        *self.current.borrow_mut() = None;
    }

    pub(super) fn file(&self, index: usize, file: &ShownFile, folding: Folding) -> Rc<DrawnFile> {
        let mut files = self.files.borrow_mut();
        if files.len() <= index {
            files.resize_with(index + 1, || None);
        }
        if let Some(drawn) = &files[index]
            && drawn.is_of(file, folding)
        {
            return drawn.clone();
        }
        let drawn = Rc::new(DrawnFile::new(file, folding));
        files[index] = Some(drawn.clone());
        drawn
    }

    pub(super) fn current_change(&self, file: &ShownFile, change: usize) -> Rc<[DiffGutterMarker]> {
        let mut current = self.current.borrow_mut();
        if let Some(held) = current.as_ref()
            && held.change == change
            && Arc::ptr_eq(&held.lines, &file.lines)
            && held.path == file.path
        {
            return held.markers.clone();
        }
        let path = SharedString::from(file.path.clone());
        let label = SharedString::from("Current change");
        let mut markers = Vec::new();
        if let Some(lines) = file.changes.get(change) {
            for (side, span) in [
                (DiffSide::Original, lines.original()),
                (DiffSide::Modified, lines.modified()),
            ] {
                for line in span.start()..span.start() + span.len() {
                    let id = format!("proofread-current-change/{side:?}/{line}");
                    markers.push(
                        DiffGutterMarker::new(
                            ElementId::Name(id.into()),
                            DiffLinePosition::new(path.clone(), side, line),
                        )
                        .with_label(label.clone()),
                    );
                }
            }
        }
        let markers: Rc<[DiffGutterMarker]> = markers.into();
        *current = Some(CurrentChange {
            lines: file.lines.clone(),
            path: file.path.clone(),
            change,
            markers: markers.clone(),
        });
        markers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::FileId;

    const FOLDING: Folding = Folding {
        context: Some(3),
        min_folded: 2,
    };

    fn file(path: &str, changed: usize, count: usize) -> ShownFile {
        let mut patch = format!("--- a/f\n+++ b/f\n@@ -1,{count} +1,{count} @@\n");
        for line in 1..=count {
            patch.push_str(&if line == changed {
                format!("-old {line}\n+new {line}\n")
            } else {
                format!(" line {line}\n")
            });
        }
        ShownFile {
            file: FileId::new(path),
            path: path.to_owned(),
            changes: Vec::new(),
            scopes: Vec::new(),
            unsupported: None,
            summary: None,
            lines: lines::patch_lines(&patch),
            one_sided: false,
            document: gpui_kit::component::diff::DiffFile::unchanged(path, ""),
            moved: Vec::new(),
            whitespace_hidden: 0,
            other: None,
        }
    }

    fn end(drawn: &DrawnFile) -> Option<usize> {
        drawn.end.as_ref().map(DiffLinePosition::line)
    }

    #[test]
    fn a_file_is_worked_out_once_and_again_when_it_or_the_folding_changes() {
        let drawn = DrawnFiles::default();
        let first = file("a.rs", 10, 40);
        let held = drawn.file(0, &first, FOLDING);
        assert_eq!(end(&held), Some(13), "three lines past the change");
        assert!(Rc::ptr_eq(&held, &drawn.file(0, &first, FOLDING)));

        let everything = Folding {
            context: None,
            min_folded: 2,
        };
        assert_eq!(end(&drawn.file(0, &first, everything)), Some(40));

        let read_again = file("a.rs", 20, 40);
        assert_eq!(
            end(&drawn.file(0, &read_again, FOLDING)),
            Some(23),
            "a file read again in the same place is not answered from before"
        );
        let other = ShownFile {
            path: "b.rs".to_owned(),
            ..read_again
        };
        let other = drawn.file(0, &other, FOLDING);
        assert_eq!(
            other.end.as_ref().map(|end| end.path().to_string()),
            Some("b.rs".to_owned())
        );
    }

    #[test]
    fn the_end_moves_only_for_an_open_line_in_the_last_fold() {
        let drawn = DrawnFiles::default();
        let held = drawn.file(0, &file("a.rs", 20, 40), FOLDING);
        let end = |path: &str, line| {
            let open = DiffLinePosition::new(path.to_owned(), DiffSide::Modified, line);
            held.end_with_open(&[open]).map(|end| end.line())
        };
        assert_eq!(held.end_with_open(&[]).map(|end| end.line()), Some(23));
        assert_eq!(end("a.rs", 5), Some(23), "a fold before the change");
        assert_eq!(end("a.rs", 30), Some(40), "the last fold opens whole");
        assert_eq!(end("b.rs", 30), Some(23), "another file's line");
    }
}
