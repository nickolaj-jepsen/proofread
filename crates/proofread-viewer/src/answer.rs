use std::sync::Arc;

use proofread_comparison::base64;
use serde::Deserialize;

use crate::{MAX_ANSWER_BYTES, PicturePair, TextDiff};

const MAX_PARTS: usize = 64;
const MAX_ROWS: usize = 500;
const MAX_COLUMNS: usize = 8;
const MAX_DEPTH: usize = 12;
const MAX_PAIRS: usize = 8;
const MAX_TEXT: usize = 400;
const MAX_SUMMARY: usize = 200;

/// Of compared text, in all the parts. What is over it is counted, not refused.
const MAX_LINES: usize = 1000;

/// What a plugin's viewer says of a changed file, checked and bounded.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewerAnswer {
    pub summary: String,
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// One line each.
    Rows {
        title: Option<String>,
        rows: Vec<Row>,
    },
    Table {
        title: Option<String>,
        columns: Vec<String>,
        rows: Vec<TableRow>,
    },
    /// Keys within keys, in the order they are read.
    Tree {
        title: Option<String>,
        nodes: Vec<Node>,
    },
    Pictures {
        title: Option<String>,
        pair: Arc<PicturePair>,
    },
    /// What the plugin made readable of both sides, compared here.
    Text {
        title: Option<String>,
        diff: TextDiff,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    #[default]
    Same,
    Added,
    Removed,
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub text: String,
    #[serde(default)]
    pub change: Change,
    /// What the reviewer should not miss about it, in a word or two.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableRow {
    pub cells: Vec<String>,
    #[serde(default)]
    pub change: Change,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// How many nodes it is within.
    #[serde(default)]
    pub depth: usize,
    pub key: String,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub change: Change,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    summary: String,
    #[serde(default)]
    parts: Vec<GivenPart>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum GivenPart {
    Rows {
        #[serde(default)]
        title: Option<String>,
        rows: Vec<Row>,
    },
    Table {
        #[serde(default)]
        title: Option<String>,
        columns: Vec<String>,
        rows: Vec<TableRow>,
    },
    Tree {
        #[serde(default)]
        title: Option<String>,
        nodes: Vec<Node>,
    },
    /// Each side as base64, or an SVG as it is.
    Pictures {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        original: Option<String>,
        #[serde(default)]
        modified: Option<String>,
    },
    Text {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        original: Option<String>,
        #[serde(default)]
        modified: Option<String>,
    },
}

impl ViewerAnswer {
    /// The error says what the plugin's author has to change.
    pub fn from_json(json: &str) -> Result<Self, String> {
        if json.len() > MAX_ANSWER_BYTES {
            return Err(format!(
                "the answer is {} bytes; at most {MAX_ANSWER_BYTES} are accepted",
                json.len()
            ));
        }
        let given: Given = serde_json::from_str(json).map_err(|error| error.to_string())?;
        let summary = line(&given.summary, "`summary`", MAX_SUMMARY)?;
        if summary.is_empty() {
            return Err("`summary` must not be empty".to_owned());
        }
        within(given.parts.len(), MAX_PARTS, "parts")?;
        let mut room = Room {
            rows: MAX_ROWS,
            pairs: MAX_PAIRS,
            lines: MAX_LINES,
        };
        let parts = given
            .parts
            .into_iter()
            .enumerate()
            .map(|(index, part)| {
                room.check(part)
                    .map_err(|problem| format!("part {index}: {problem}"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { summary, parts })
    }
}

/// What the parts share: together they are drawn as one block.
struct Room {
    rows: usize,
    pairs: usize,
    lines: usize,
}

impl Room {
    fn take(&mut self, rows: usize) -> Result<(), String> {
        self.rows = self
            .rows
            .checked_sub(rows)
            .ok_or_else(|| format!("an answer holds at most {MAX_ROWS} rows in all its parts"))?;
        Ok(())
    }

    fn check(&mut self, part: GivenPart) -> Result<Part, String> {
        Ok(match part {
            GivenPart::Rows { title, mut rows } => {
                self.take(rows.len())?;
                for row in &mut rows {
                    row.text = line(&row.text, "`text`", MAX_TEXT)?;
                    row.note = optional(row.note.take(), "`note`")?;
                }
                Part::Rows {
                    title: optional(title, "`title`")?,
                    rows,
                }
            }
            GivenPart::Table {
                title,
                columns,
                mut rows,
            } => {
                if columns.is_empty() {
                    return Err("a table needs a column".to_owned());
                }
                within(columns.len(), MAX_COLUMNS, "columns")?;
                self.take(rows.len())?;
                for (index, row) in rows.iter_mut().enumerate() {
                    if row.cells.len() != columns.len() {
                        return Err(format!(
                            "row {index} has {} cells for {} columns",
                            row.cells.len(),
                            columns.len()
                        ));
                    }
                    for cell in &mut row.cells {
                        *cell = line(cell, "a cell", MAX_TEXT)?;
                    }
                    row.note = optional(row.note.take(), "`note`")?;
                }
                Part::Table {
                    title: optional(title, "`title`")?,
                    columns: columns
                        .iter()
                        .map(|column| line(column, "a column", MAX_TEXT))
                        .collect::<Result<_, _>>()?,
                    rows,
                }
            }
            GivenPart::Tree { title, mut nodes } => {
                self.take(nodes.len())?;
                let mut deepest = 0;
                for (index, node) in nodes.iter_mut().enumerate() {
                    if node.depth > MAX_DEPTH || node.depth > deepest {
                        return Err(format!(
                            "node {index} is at depth {}, which is not within the node before it \
                             or is deeper than {MAX_DEPTH}",
                            node.depth
                        ));
                    }
                    deepest = node.depth + 1;
                    node.key = line(&node.key, "`key`", MAX_TEXT)?;
                    node.before = optional(node.before.take(), "`before`")?;
                    node.after = optional(node.after.take(), "`after`")?;
                }
                Part::Tree {
                    title: optional(title, "`title`")?,
                    nodes,
                }
            }
            GivenPart::Pictures {
                title,
                original,
                modified,
            } => {
                self.pairs = self
                    .pairs
                    .checked_sub(1)
                    .ok_or_else(|| format!("an answer holds at most {MAX_PAIRS} picture pairs"))?;
                if original.is_none() && modified.is_none() {
                    return Err("`pictures` needs `original` or `modified`".to_owned());
                }
                let decode = |side: Option<String>, name: &str| {
                    side.map(|side| match side.trim_start().starts_with('<') {
                        true => Ok(side.into_bytes()),
                        false => base64::decode_within(&side, name, MAX_ANSWER_BYTES),
                    })
                    .transpose()
                };
                let original = decode(original, "`original`")?;
                let modified = decode(modified, "`modified`")?;
                Part::Pictures {
                    title: optional(title, "`title`")?,
                    pair: Arc::new(PicturePair::read(
                        picture_side(original.as_deref()),
                        picture_side(modified.as_deref()),
                    )),
                }
            }
            GivenPart::Text {
                title,
                original,
                modified,
            } => {
                if original.is_none() && modified.is_none() {
                    return Err("`text` needs `original` or `modified`".to_owned());
                }
                let diff = TextDiff::between(original.as_deref(), modified.as_deref(), self.lines);
                self.lines -= diff.lines().len();
                Part::Text {
                    title: optional(title, "`title`")?,
                    diff,
                }
            }
        })
    }
}

/// There is no path to tell what it is by, but an SVG is text.
fn picture_side(bytes: Option<&[u8]>) -> Option<(&'static str, Result<&[u8], String>)> {
    let bytes = bytes?;
    let is_svg = bytes.trim_ascii_start().starts_with(b"<");
    Some((if is_svg { "picture.svg" } else { "picture" }, Ok(bytes)))
}

fn within(count: usize, most: usize, what: &str) -> Result<(), String> {
    if count > most {
        return Err(format!(
            "{count} {what} are given; at most {most} are accepted"
        ));
    }
    Ok(())
}

fn optional(text: Option<String>, what: &str) -> Result<Option<String>, String> {
    let text = text.map(|text| line(&text, what, MAX_TEXT)).transpose()?;
    Ok(text.filter(|text| !text.is_empty()))
}

/// One line: what would break it or cannot be seen is a space.
fn line(text: &str, what: &str, most: usize) -> Result<String, String> {
    let count = text.chars().count();
    if count > most {
        return Err(format!(
            "{what} has {count} characters; at most {most} are accepted"
        ));
    }
    let clean: String = text
        .chars()
        .map(|one| if one.is_control() { ' ' } else { one })
        .collect();
    Ok(clean.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PictureSide;

    fn refused(json: &str) -> String {
        ViewerAnswer::from_json(json).expect_err("the answer is refused")
    }

    #[test]
    fn every_kind_of_part_is_read() {
        let svg =
            base64::encode(br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"/>"#);
        let answer = ViewerAnswer::from_json(&format!(
            r#"{{"summary": "1 changed", "parts": [
                {{"kind": "rows", "rows": [{{"text": "a\nb", "change": "added", "note": "new"}}]}},
                {{"kind": "table", "title": "Packages", "columns": ["Name", "Version"],
                  "rows": [{{"cells": ["gpui", "1.0"], "change": "changed"}}]}},
                {{"kind": "tree", "nodes": [{{"key": "server"}},
                  {{"depth": 1, "key": "port", "before": "80", "after": "8080", "change": "changed"}}]}},
                {{"kind": "pictures", "modified": "{svg}"}}
            ]}}"#
        ))
        .expect("a full answer");
        assert_eq!(answer.summary, "1 changed");
        let [rows, table, tree, pictures] = answer.parts.as_slice() else {
            panic!("four parts: {answer:?}");
        };
        assert_eq!(
            rows,
            &Part::Rows {
                title: None,
                rows: vec![Row {
                    text: "a b".to_owned(),
                    change: Change::Added,
                    note: Some("new".to_owned()),
                }],
            },
            "a line stays one line"
        );
        assert!(matches!(table, Part::Table { rows, .. } if rows[0].change == Change::Changed));
        assert!(matches!(tree, Part::Tree { nodes, .. } if nodes[1].depth == 1));
        let Part::Pictures { pair, .. } = pictures else {
            panic!("pictures: {pictures:?}");
        };
        assert_eq!(pair.original(), &PictureSide::Missing);
        assert!(pair.modified().picture().is_some());
    }

    #[test]
    fn an_answer_that_is_not_as_agreed_says_what_is_wrong() {
        let part = |part: &str| refused(&format!(r#"{{"summary": "x", "parts": [{part}]}}"#));
        for (said, wanted) in [
            (refused(r#"{"summary": " "}"#), "must not be empty"),
            (refused(r#"{"summary": "x", "rows": []}"#), "unknown field"),
            (refused(r#"[]"#), "invalid"),
            (part(r#"{"kind": "chart"}"#), "unknown variant"),
            (
                part(r#"{"kind": "rows", "rows": [], "colour": 1}"#),
                "unknown field",
            ),
            (
                part(r#"{"kind": "table", "columns": ["a", "b"], "rows": [{"cells": ["1"]}]}"#),
                "1 cells for 2 columns",
            ),
            (
                part(r#"{"kind": "tree", "nodes": [{"depth": 1, "key": "a"}]}"#),
                "node 0 is at depth 1",
            ),
            (
                part(r#"{"kind": "pictures"}"#),
                "needs `original` or `modified`",
            ),
            (part(r#"{"kind": "pictures", "original": "?"}"#), "base64"),
            (
                part(r#"{"kind": "text"}"#),
                "needs `original` or `modified`",
            ),
        ] {
            assert!(said.contains(wanted), "{said:?} should say {wanted:?}");
        }
    }

    #[test]
    fn the_parts_share_one_bound_on_their_rows() {
        let rows = |count: usize| {
            let rows = vec![r#"{"text": "a"}"#; count].join(",");
            format!(r#"{{"kind": "rows", "rows": [{rows}]}}"#)
        };
        let answer = |counts: [usize; 2]| {
            let parts = counts.map(rows).join(",");
            ViewerAnswer::from_json(&format!(r#"{{"summary": "x", "parts": [{parts}]}}"#))
        };
        assert!(answer([MAX_ROWS - 1, 1]).is_ok());
        assert!(answer([MAX_ROWS - 1, 2]).is_err());
    }

    #[test]
    fn compared_text_shares_a_bound_that_cuts_it_short() {
        let text = "a\\n".repeat(MAX_LINES - 1);
        let part = format!(r#"{{"kind": "text", "title": "Cell", "modified": "{text}"}}"#);
        let answer = ViewerAnswer::from_json(&format!(
            r#"{{"summary": "x", "parts": [{part}, {part}, {part}]}}"#
        ))
        .expect("long text is not refused");
        let held: Vec<_> = answer
            .parts
            .iter()
            .map(|part| match part {
                Part::Text { diff, .. } => (diff.lines().len(), diff.left_out()),
                other => panic!("text: {other:?}"),
            })
            .collect();
        assert_eq!(
            held,
            [(MAX_LINES - 1, 0), (1, MAX_LINES - 2), (0, MAX_LINES - 1)]
        );
    }

    #[test]
    fn a_drawing_may_be_given_as_it_is() {
        let answer = ViewerAnswer::from_json(
            r#"{"summary": "x", "parts": [{"kind": "pictures", "modified":
                "\n<svg xmlns='http://www.w3.org/2000/svg' width='2' height='2'/>"}]}"#,
        )
        .expect("an answer");
        assert!(matches!(&answer.parts[0], Part::Pictures { pair, .. }
            if pair.modified().picture().is_some()));
    }
}
