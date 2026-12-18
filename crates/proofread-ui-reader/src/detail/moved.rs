//! What tells a block that only moved from one that was taken out or written.

use super::*;

const MOVED: &str = "proofread-moved/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    /// On a block's first line: the way to its other place.
    Up,
    Down,
    /// On the lines after it.
    Bar,
}

impl Shape {
    const ALL: [(Self, &'static str); 3] =
        [(Self::Up, "up"), (Self::Down, "down"), (Self::Bar, "bar")];
}

/// One side of a moved block: where it is, and where its other side is.
struct Place<'a> {
    path: &'a str,
    side: DiffSide,
    here: LineSpan,
    there: LineSpan,
}

impl Place<'_> {
    fn marker(&self, shape: Shape, line: usize) -> DiffGutterMarker {
        let (side, path) = (self.side, self.path);
        let name = Shape::ALL
            .iter()
            .find_map(|(named, name)| (*named == shape).then_some(*name))
            .unwrap_or_default();
        DiffGutterMarker::new(
            ElementId::Name(format!("{MOVED}{name}/{side:?}/{line}/{path}").into()),
            DiffLinePosition::new(path.to_owned(), side, line),
        )
    }
}

impl ReviewDetail {
    fn moved_places(&self) -> impl Iterator<Item = Place<'_>> {
        let files = self.shown.iter().flat_map(|shown| &shown.files);
        files.flat_map(|file| {
            file.moved.iter().flat_map(|block| {
                [
                    (DiffSide::Original, block.original(), block.modified()),
                    (DiffSide::Modified, block.modified(), block.original()),
                ]
                .map(|(side, here, there)| Place {
                    path: &file.path,
                    side,
                    here,
                    there,
                })
            })
        })
    }

    pub(super) fn moved_markers(&self) -> Vec<DiffGutterMarker> {
        self.moved_places()
            .map(|place| {
                let shape = if place.there.start() > place.here.start() {
                    Shape::Down
                } else {
                    Shape::Up
                };
                place.marker(shape, place.here.start()).with_label(words(
                    place.side,
                    place.here,
                    place.there,
                ))
            })
            .collect()
    }

    /// The lines are not filled behind their code: over the fill of a removed
    /// or an added line that takes the code below its contrast.
    pub(super) fn moved_bars(&self) -> Vec<DiffGutterMarker> {
        self.moved_places()
            .flat_map(|place| {
                let first = place.here.start();
                (first + 1..first + place.here.len())
                    .map(move |line| place.marker(Shape::Bar, line).with_label("Moved"))
            })
            .collect()
    }
}

/// What a moved block's marker is drawn as, and the file it is in.
pub(super) fn shape_of(id: &ElementId) -> Option<(Shape, &str)> {
    let ElementId::Name(name) = id else {
        return None;
    };
    let mut parts = name.strip_prefix(MOVED)?.splitn(4, '/');
    let drawn = parts.next()?;
    let (shape, _) = Shape::ALL.into_iter().find(|(_, name)| *name == drawn)?;
    Some((shape, parts.nth(2)?))
}

/// The diff keeps one marker for a line, so this also holds the `anchor` the
/// scroll is read from, which would otherwise be there.
pub(super) fn render_marker(
    marker: &DiffGutterMarker,
    shape: Shape,
    anchor: Option<gpui_kit::AnyElement>,
    cx: &App,
) -> gpui_kit::AnyElement {
    let colour = cx.theme().info;
    let drawn = match shape {
        Shape::Up => Icon::new(IconName::ArrowUp).size_3().into_any_element(),
        Shape::Down => Icon::new(IconName::ArrowDown).size_3().into_any_element(),
        Shape::Bar => div().w_0p5().h_full().bg(colour).into_any_element(),
    };
    div()
        .id(marker.id().clone())
        .role(Role::Label)
        .test_support()
        .aria_label(marker.label().clone())
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .size_full()
        .text_color(colour)
        .children(anchor)
        .child(drawn)
        .into_any_element()
}

fn words(side: DiffSide, here: LineSpan, there: LineSpan) -> String {
    let way = if side == DiffSide::Original {
        "to"
    } else {
        "from"
    };
    format!("{} lines moved {way} line {}", here.len(), there.start())
}

/// What a file's heading says of its current change.
pub(super) fn change_words(change: &ChangedLines, moved: &[MovedLines]) -> Option<String> {
    let holds = |span: LineSpan, block: LineSpan| {
        (span.start()..span.start() + span.len()).contains(&block.start())
    };
    let mut blocks = moved.iter().filter_map(|block| {
        let (original, modified) = (block.original(), block.modified());
        if holds(change.modified(), modified) {
            Some(words(DiffSide::Modified, modified, original))
        } else if holds(change.original(), original) {
            Some(words(DiffSide::Original, original, modified))
        } else {
            None
        }
    });
    let first = blocks.next()?;
    Some(match blocks.count() {
        0 => first,
        1 => format!("{first}, and 1 more block"),
        more => format!("{first}, and {more} more blocks"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_names_its_shape_and_its_file() {
        let place = Place {
            path: "src/deep/shop.rs",
            side: DiffSide::Original,
            here: span(4, 5),
            there: span(40, 5),
        };
        for (shape, _) in Shape::ALL {
            assert_eq!(
                shape_of(place.marker(shape, 4).id()),
                Some((shape, "src/deep/shop.rs"))
            );
        }
        assert_eq!(shape_of(&ElementId::Name("proofread-cursor".into())), None);
    }

    fn span(start: usize, len: usize) -> LineSpan {
        LineSpan::new(start, len)
    }

    #[test]
    fn a_change_says_where_its_block_went_or_came_from() {
        let moved = [MovedLines::new(span(4, 5), span(40, 5))];
        let taken_out = ChangedLines::new(span(3, 8), span(2, 0));
        let put_in = ChangedLines::new(span(45, 0), span(39, 7));
        let other = ChangedLines::new(span(20, 1), span(12, 1));

        assert_eq!(
            change_words(&taken_out, &moved).as_deref(),
            Some("5 lines moved to line 40")
        );
        assert_eq!(
            change_words(&put_in, &moved).as_deref(),
            Some("5 lines moved from line 4")
        );
        assert_eq!(change_words(&other, &moved), None);
    }
}
