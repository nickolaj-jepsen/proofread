/// How many levels of quote or list the parser is asked to nest before the
/// text is left unstyled: its cost grows steeply with depth.
const MAX_DEPTH: usize = 32;

/// How many `*` and `_` one paragraph may hold: the parser pairs them in time
/// that grows with the square of their number when they interleave.
const MAX_EMPHASIS_MARKS: usize = 4_000;

/// Whether `text` is too costly to parse for styling: some line opens more
/// than `MAX_DEPTH` quotes and list items (two columns of indent count as one
/// level), or some paragraph holds more than `MAX_EMPHASIS_MARKS` emphasis
/// marks. One pass over the text.
pub(crate) fn too_costly(text: &str) -> bool {
    let mut marks = 0;
    for line in text.split('\n') {
        if depth(line) > MAX_DEPTH {
            return true;
        }
        if line.trim().is_empty() {
            marks = 0;
        }
        marks += line
            .bytes()
            .filter(|byte| matches!(byte, b'*' | b'_'))
            .count();
        if marks > MAX_EMPHASIS_MARKS {
            return true;
        }
    }
    false
}

fn depth(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut at = 0;
    let mut columns = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b' ' => columns += 1,
            b'\t' => columns += 4,
            _ => break,
        }
        at += 1;
    }
    let mut levels = columns / 2;
    while let Some(&byte) = bytes.get(at) {
        let marker = match byte {
            b'>' => 1,
            b'-' | b'*' | b'+' if matches!(bytes.get(at + 1), Some(b' ' | b'\t')) => 1,
            b'0'..=b'9' => {
                let digits = bytes[at..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                match (bytes.get(at + digits), bytes.get(at + digits + 1)) {
                    (Some(b'.' | b')'), Some(b' ' | b'\t')) => digits + 1,
                    _ => break,
                }
            }
            b' ' | b'\t' => {
                at += 1;
                continue;
            }
            _ => break,
        };
        // A digit marker's length is its digits and delimiter; the others take one byte.
        levels += 1;
        at += marker;
        if levels > MAX_DEPTH {
            break;
        }
    }
    levels
}
