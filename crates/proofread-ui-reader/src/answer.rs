//! What a plugin's viewer said of a file, drawn by Proofread.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, rems,
};
use proofread_viewer::{Change, Node, Part, Row, TableRow, TextLine, ViewerAnswer};

use crate::picture::{PictureView, PreparedPictures};

/// Rows of a part that are drawn before the reviewer asks for the rest.
const FIRST_ROWS: usize = 20;

/// Lines of compared text stand closer, and say less each.
const FIRST_LINES: usize = 40;

/// An answer whose pictures are ready to be drawn.
pub struct PreparedAnswer {
    answer: Arc<ViewerAnswer>,
    pictures: Vec<PreparedPictures>,
}

impl PreparedAnswer {
    pub fn new(answer: ViewerAnswer) -> Self {
        let pictures = answer
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Pictures { pair, .. } => Some(PreparedPictures::new(pair)),
                _ => None,
            })
            .collect();
        Self {
            answer: Arc::new(answer),
            pictures,
        }
    }
}

pub struct AnswerView {
    answer: Arc<ViewerAnswer>,
    /// One for each part that is a pair of pictures, in their order.
    pictures: Vec<Entity<PictureView>>,
    /// The parts whose every row is drawn.
    whole: HashSet<usize>,
}

impl AnswerView {
    pub fn new(prepared: PreparedAnswer, cx: &mut Context<Self>) -> Self {
        let pictures = prepared.pictures.into_iter();
        Self {
            answer: prepared.answer,
            pictures: pictures
                .map(|pictures| cx.new(|cx| PictureView::new(pictures, cx)))
                .collect(),
            whole: HashSet::new(),
        }
    }

    pub fn summary(&self) -> &str {
        &self.answer.summary
    }

    pub fn has_parts(&self) -> bool {
        !self.answer.parts.is_empty()
    }

    fn rows<T>(
        &self,
        part: usize,
        rows: &[T],
        first: usize,
        draw: impl Fn(usize, &T) -> AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_whole = self.whole.contains(&part);
        let shown = if is_whole { rows.len() } else { first };
        let more = (rows.len() > first).then(|| {
            let label = if is_whole {
                format!("Show the first {first}")
            } else {
                format!("Show all {}", rows.len())
            };
            div().flex().child(
                Button::new(SharedString::from(format!("proofread-viewer-all/{part}")))
                    .small()
                    .outline()
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.whole.remove(&part) {
                            this.whole.insert(part);
                        }
                        cx.notify();
                    })),
            )
        });
        let rows = rows.iter().take(shown).enumerate();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .when(first == FIRST_ROWS, |rows| rows.gap_1())
                    .children(rows.map(|(at, row)| draw(at, row))),
            )
            .children(more)
            .into_any_element()
    }

    fn part(&self, at: usize, part: &Part, cx: &mut Context<Self>) -> (Option<String>, AnyElement) {
        match part {
            Part::Rows { title, rows } => {
                let look = Look::of(cx);
                let draw = |index: usize, row: &Row| {
                    let cells = [cell(1.).child(row.text.clone())]
                        .into_iter()
                        .chain(note(row.note.as_deref(), look));
                    line((at, index), row.change, said_row(row), look, cells)
                };
                (title.clone(), self.rows(at, rows, FIRST_ROWS, draw, cx))
            }
            Part::Table {
                title,
                columns,
                rows,
            } => {
                let look = Look::of(cx);
                let has_notes = rows.iter().any(|row| row.note.is_some());
                let heading = div()
                    .flex()
                    .gap_2()
                    .text_size(proofread_theme::SMALL)
                    .text_color(look.quiet)
                    .child(div().w(SIGN).flex_shrink_0())
                    .children(
                        columns
                            .iter()
                            .enumerate()
                            .map(|(at, name)| cell(share(at)).child(name.clone())),
                    )
                    .children(has_notes.then(|| cell(1.)));
                let draw = |index: usize, row: &TableRow| {
                    let cells = row.cells.iter().enumerate();
                    let cells = cells.map(|(at, text)| cell(share(at)).child(text.clone()));
                    let note = has_notes.then(|| {
                        cell(1.)
                            .text_color(look.warning)
                            .children(row.note.clone().map(SharedString::from))
                    });
                    let said = said_cells(columns, row);
                    line((at, index), row.change, said, look, cells.chain(note))
                };
                let rows = self.rows(at, rows, FIRST_ROWS, draw, cx);
                let table = div().flex().flex_col().gap_1().child(heading).child(rows);
                (title.clone(), table.into_any_element())
            }
            Part::Tree { title, nodes } => {
                let look = Look::of(cx);
                let draw = |index: usize, node: &Node| {
                    let cells = [
                        cell(1.).pl(rems(node.depth as f32)).child(node.key.clone()),
                        cell(2.).children(values(node)),
                    ];
                    line((at, index), node.change, said_node(node), look, cells)
                };
                (title.clone(), self.rows(at, nodes, FIRST_ROWS, draw, cx))
            }
            Part::Pictures { title, .. } => {
                let before = self.answer.parts[..at].iter();
                let index = before
                    .filter(|part| matches!(part, Part::Pictures { .. }))
                    .count();
                let view = self.pictures.get(index).cloned();
                (title.clone(), div().children(view).into_any_element())
            }
            Part::Text { title, diff } => {
                let look = Look::of(cx);
                let draw = |index: usize, line: &TextLine| text_line((at, index), line, look);
                let lines = self.rows(at, diff.lines(), FIRST_LINES, draw, cx);
                let left_out = (diff.left_out() > 0).then(|| {
                    div()
                        .text_color(look.quiet)
                        .child(format!("{} more lines are not shown", diff.left_out()))
                });
                let text = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(proofread_theme::SMALL)
                    .child(lines)
                    .children(left_out);
                (title.clone(), text.into_any_element())
            }
        }
    }
}

const SIGN: gpui_kit::Rems = proofread_theme::at_base(12.);

#[derive(Clone, Copy)]
struct Look {
    quiet: Hsla,
    added: Hsla,
    removed: Hsla,
    warning: Hsla,
}

impl Look {
    fn of(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            quiet: theme.muted_foreground,
            added: theme.success,
            removed: theme.danger,
            warning: proofread_theme::look(cx).warning_text,
        }
    }

    /// The sign says it to those who do not tell the colours apart.
    fn sign(self, change: Change) -> (&'static str, Hsla) {
        match change {
            Change::Same => ("", self.quiet),
            Change::Added => ("+", self.added),
            Change::Removed => ("\u{2212}", self.removed),
            Change::Changed => ("~", self.quiet),
        }
    }
}

/// A row is found by its first column, so that one has the most room.
fn share(column: usize) -> f32 {
    if column == 0 { 2. } else { 1. }
}

fn cell(share: f32) -> Div {
    div()
        .flex_grow(share)
        .flex_shrink(1.)
        .flex_basis(rems(0.))
        .min_w_0()
        .whitespace_normal()
}

/// The parts of a line have their own shares of its width.
fn line(
    (part, index): (usize, usize),
    change: Change,
    said: String,
    look: Look,
    cells: impl IntoIterator<Item = Div>,
) -> AnyElement {
    let (sign, colour) = look.sign(change);
    div()
        .id(SharedString::from(format!(
            "proofread-viewer-row/{part}/{index}"
        )))
        .role(Role::ListItem)
        .test_support()
        .aria_label(said)
        .flex()
        .items_start()
        .gap_2()
        .child(div().w(SIGN).flex_shrink_0().text_color(colour).child(sign))
        .children(cells)
        .into_any_element()
}

fn text_line((part, index): (usize, usize), line: &TextLine, look: Look) -> AnyElement {
    let (change, text, said) = match line {
        TextLine::Unchanged(count) => {
            let said = unchanged(*count);
            (None, said.clone(), said)
        }
        TextLine::Held { change, text } => {
            let said = format!("{}{text}", change_word(*change));
            (Some(*change), text.clone(), said)
        }
    };
    let (sign, colour) = look.sign(change.unwrap_or_default());
    div()
        .id(SharedString::from(format!(
            "proofread-viewer-line/{part}/{index}"
        )))
        .role(Role::ListItem)
        .test_support()
        .aria_label(said)
        .flex()
        .items_start()
        .gap_2()
        .px_1()
        .when(change.is_none(), |line| line.py_1().text_color(look.quiet))
        .when(
            matches!(change, Some(Change::Added | Change::Removed)),
            |line| line.bg(colour.opacity(0.12)),
        )
        .child(div().w(SIGN).flex_shrink_0().text_color(colour).child(sign))
        .child(cell(1.).child(if text.is_empty() {
            // Keeps the height of a line.
            " ".to_owned()
        } else {
            text
        }))
        .into_any_element()
}

fn unchanged(count: usize) -> String {
    match count {
        1 => "1 unchanged line".to_owned(),
        count => format!("{count} unchanged lines"),
    }
}

fn note(note: Option<&str>, look: Look) -> Option<Div> {
    note.map(|note| {
        div()
            .flex_shrink_0()
            .text_color(look.warning)
            .child(note.to_owned())
    })
}

fn values(node: &Node) -> Option<String> {
    match (&node.before, &node.after) {
        (Some(before), Some(after)) if before == after => Some(after.clone()),
        (Some(before), Some(after)) => Some(format!("{before} \u{2192} {after}")),
        (Some(one), None) | (None, Some(one)) => Some(one.clone()),
        (None, None) => None,
    }
}

fn change_word(change: Change) -> &'static str {
    match change {
        Change::Same => "",
        Change::Added => "Added: ",
        Change::Removed => "Removed: ",
        Change::Changed => "Changed: ",
    }
}

fn with_note(mut said: String, note: Option<&str>) -> String {
    if let Some(note) = note {
        said.push_str(" · ");
        said.push_str(note);
    }
    said
}

fn said_row(row: &Row) -> String {
    let said = format!("{}{}", change_word(row.change), row.text);
    with_note(said, row.note.as_deref())
}

fn said_cells(columns: &[String], row: &TableRow) -> String {
    let cells: Vec<String> = columns
        .iter()
        .zip(&row.cells)
        .filter(|(_, cell)| !cell.is_empty())
        .map(|(column, cell)| format!("{column} {cell}"))
        .collect();
    let said = format!("{}{}", change_word(row.change), cells.join(", "));
    with_note(said, row.note.as_deref())
}

fn said_node(node: &Node) -> String {
    let values = values(node).map(|values| format!(" {values}"));
    format!(
        "{}{}{}",
        change_word(node.change),
        node.key,
        values.unwrap_or_default()
    )
}

impl Render for AnswerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let answer = Arc::clone(&self.answer);
        let parts: Vec<_> = answer
            .parts
            .iter()
            .enumerate()
            .map(|(at, part)| self.part(at, part, cx))
            .collect();
        let quiet = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_4()
            .min_w_0()
            .children(parts.into_iter().map(|(title, content)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .children(title.map(|title| div().text_color(quiet).child(title)))
                    .child(content)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_said_with_its_change_its_columns_and_its_note() {
        let columns = ["Package", "Before", "After"].map(str::to_owned);
        let row = TableRow {
            cells: ["syn", "", "3.0.0"].map(str::to_owned).to_vec(),
            change: Change::Added,
            note: Some("now in 2 versions".to_owned()),
        };
        assert_eq!(
            said_cells(&columns, &row),
            "Added: Package syn, After 3.0.0 · now in 2 versions"
        );
        let node = |before: Option<&str>, after: Option<&str>, change| Node {
            depth: 1,
            key: "port".to_owned(),
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
            change,
        };
        for (node, wanted) in [
            (
                node(Some("1"), Some("2"), Change::Changed),
                "Changed: port 1 \u{2192} 2",
            ),
            (node(None, Some("2"), Change::Added), "Added: port 2"),
            (node(Some("1"), Some("1"), Change::Same), "port 1"),
            (node(None, None, Change::Same), "port"),
        ] {
            assert_eq!(said_node(&node), wanted);
        }
    }
}
