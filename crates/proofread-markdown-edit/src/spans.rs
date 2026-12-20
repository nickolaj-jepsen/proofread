use std::ops::Range;

/// A run of a field's text drawn one way: `range` is in UTF-8 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Span {
    pub range: Range<usize>,
    pub style: Style,
}

/// What the Markdown makes of a run of text. A marker is the Markdown's own
/// punctuation (`**`, `` ` ``, `#`, `>`, a list bullet), drawn faded and never hidden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub code: bool,
    pub heading: bool,
    pub link: bool,
    pub quote: bool,
    pub marker: bool,
}

/// How `text` is drawn as Markdown source: sorted runs that do not overlap,
/// leaving out plain text. Text too costly to parse in a keystroke (nested deep, or thick with
/// `*` and `_`) has none.
pub fn spans(text: &str) -> Vec<Span> {
    if crate::nesting::too_costly(text) {
        return Vec::new();
    }
    let Ok(tree) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) else {
        return Vec::new();
    };
    let mut marks = Marks {
        text,
        found: Vec::new(),
    };
    // Each node with whether a quote holds it: the outermost quote marks the
    // `>` of every quote inside it.
    let mut nodes = vec![(&tree, false)];
    while let Some((node, quoted)) = nodes.pop() {
        if !quoted || !matches!(node, markdown::mdast::Node::Blockquote(_)) {
            marks.node(node);
        }
        let quoted = quoted || matches!(node, markdown::mdast::Node::Blockquote(_));
        if let Some(children) = node.children() {
            nodes.extend(children.iter().map(|child| (child, quoted)));
        }
    }
    flatten(marks.found)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Strong,
    Emphasis,
    Code,
    Heading,
    Link,
    Quote,
    Marker,
}

const MARKS: usize = 7;

struct Marks<'a> {
    text: &'a str,
    found: Vec<(Range<usize>, Mark)>,
}

impl Marks<'_> {
    fn node(&mut self, node: &markdown::mdast::Node) {
        use markdown::mdast::Node;
        let Some(range) = range_of(node) else {
            return;
        };
        let inner = node.children().and_then(|children| {
            let start = range_of(children.first()?)?.start;
            let end = range_of(children.last()?)?.end;
            (start <= end).then_some(start..end)
        });
        match node {
            Node::Strong(_) => self.wrapped(range, inner, Mark::Strong),
            Node::Emphasis(_) => self.wrapped(range, inner, Mark::Emphasis),
            Node::Link(_) | Node::LinkReference(_) => self.wrapped(range, inner, Mark::Link),
            Node::Heading(_) => {
                self.push(range.clone(), Mark::Heading);
                self.wrapped(range, inner, Mark::Heading);
            }
            Node::InlineCode(_) => {
                self.push(range.clone(), Mark::Code);
                let source = &self.text[range.clone()];
                let opening = source.len() - source.trim_start_matches('`').len();
                let closing = source.len() - source.trim_end_matches('`').len();
                self.push(range.start..range.start + opening, Mark::Marker);
                self.push(range.end - closing..range.end, Mark::Marker);
            }
            Node::Blockquote(_) => {
                self.push(range.clone(), Mark::Quote);
                self.quote_markers(range);
            }
            Node::ListItem(_) => {
                let end = inner.map_or(range.end, |inner| inner.start);
                self.marker(range.start..end);
            }
            Node::Code(_) => self.fences(range),
            Node::ThematicBreak(_)
            | Node::Definition(_)
            | Node::Image(_)
            | Node::ImageReference(_) => self.marker(range),
            _ => {}
        }
    }

    fn push(&mut self, range: Range<usize>, mark: Mark) {
        if !range.is_empty() {
            self.found.push((range, mark));
        }
    }

    /// Marks `range` with its spaces left off both ends.
    fn marker(&mut self, range: Range<usize>) {
        let source = &self.text[range.clone()];
        let start = range.start + (source.len() - source.trim_start().len());
        let end = range.start + source.trim_end().len();
        if start < end {
            self.push(start..end, Mark::Marker);
        }
    }

    /// Words between markers: the words take `mark`, the rest of `range` is marker.
    fn wrapped(&mut self, range: Range<usize>, inner: Option<Range<usize>>, mark: Mark) {
        let Some(inner) = inner else {
            self.marker(range);
            return;
        };
        if mark != Mark::Heading {
            self.push(inner.clone(), mark);
        }
        self.marker(range.start..inner.start);
        self.marker(inner.end..range.end);
    }

    /// Each `>` that opens a line of the quote, nested ones included.
    fn quote_markers(&mut self, range: Range<usize>) {
        let bytes = self.text.as_bytes();
        let mut line_start = range.start;
        while line_start < range.end {
            let mut at = line_start;
            while at < range.end && matches!(bytes[at], b' ' | b'\t' | b'>') {
                if bytes[at] == b'>' {
                    self.push(at..at + 1, Mark::Marker);
                }
                at += 1;
            }
            match self.text[at..range.end].find('\n') {
                Some(newline) => line_start = at + newline + 1,
                None => break,
            }
        }
    }

    /// A fenced block's opening line and closing fence; an indented block has neither.
    fn fences(&mut self, range: Range<usize>) {
        let source = &self.text[range.clone()];
        let first_end = source.find('\n').unwrap_or(source.len());
        let opening = source[..first_end].trim_start();
        if !(opening.starts_with("```") || opening.starts_with("~~~")) {
            return;
        }
        self.marker(range.start..range.start + first_end);
        let Some(last_start) = source.rfind('\n').map(|newline| newline + 1) else {
            return;
        };
        let last = &source[last_start..];
        let fence = last.trim_start_matches([' ', '\t', '>']).trim_end();
        let fence_char = opening.as_bytes()[0];
        if fence.len() >= 3 && fence.bytes().all(|byte| byte == fence_char) {
            let start = range.start
                + last_start
                + (last.len() - last.trim_start_matches([' ', '\t', '>']).len());
            self.push(start..start + fence.len(), Mark::Marker);
        }
    }
}

fn range_of(node: &markdown::mdast::Node) -> Option<Range<usize>> {
    let position = node.position()?;
    Some(position.start.offset..position.end.offset)
}

/// Cuts overlapping marks into runs that each carry every mark over them.
fn flatten(marks: Vec<(Range<usize>, Mark)>) -> Vec<Span> {
    let mut edges: Vec<(usize, bool, Mark)> = Vec::with_capacity(marks.len() * 2);
    for (range, mark) in marks {
        edges.push((range.start, true, mark));
        edges.push((range.end, false, mark));
    }
    edges.sort_unstable_by_key(|(at, _, _)| *at);
    let mut open = [0_u32; MARKS];
    let mut spans: Vec<Span> = Vec::new();
    let mut from = 0;
    for (at, opens, mark) in edges {
        if at > from {
            let style = style_of(&open);
            if style != Style::default() {
                match spans.last_mut() {
                    Some(last) if last.range.end == from && last.style == style => {
                        last.range.end = at;
                    }
                    _ => spans.push(Span {
                        range: from..at,
                        style,
                    }),
                }
            }
            from = at;
        }
        let count = &mut open[mark as usize];
        if opens {
            *count += 1;
        } else {
            *count -= 1;
        }
    }
    spans
}

fn style_of(open: &[u32; MARKS]) -> Style {
    let on = |mark: Mark| open[mark as usize] > 0;
    Style {
        strong: on(Mark::Strong),
        emphasis: on(Mark::Emphasis),
        code: on(Mark::Code),
        heading: on(Mark::Heading),
        link: on(Mark::Link),
        quote: on(Mark::Quote),
        marker: on(Mark::Marker),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Each run's text and the names of its styles, joined by `+`.
    fn drawn(text: &str) -> Vec<(&str, String)> {
        spans(text)
            .into_iter()
            .map(|span| {
                let Style {
                    strong,
                    emphasis,
                    code,
                    heading,
                    link,
                    quote,
                    marker,
                } = span.style;
                let names = [
                    (strong, "strong"),
                    (emphasis, "emphasis"),
                    (code, "code"),
                    (heading, "heading"),
                    (link, "link"),
                    (quote, "quote"),
                    (marker, "marker"),
                ]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect::<Vec<_>>()
                .join("+");
                (&text[span.range], names)
            })
            .collect()
    }

    fn runs<'a>(expected: &[(&'a str, &str)]) -> Vec<(&'a str, String)> {
        expected
            .iter()
            .map(|(text, names)| (*text, names.to_string()))
            .collect()
    }

    #[test]
    fn bold_words_are_strong_between_faded_markers() {
        assert_eq!(
            drawn("**bold**"),
            runs(&[("**", "marker"), ("bold", "strong"), ("**", "marker")])
        );
        assert_eq!(
            drawn("an _it_ word"),
            runs(&[("_", "marker"), ("it", "emphasis"), ("_", "marker")])
        );
    }

    #[test]
    fn inline_code_is_tinted_with_its_backticks_faded() {
        assert_eq!(
            drawn("`x`"),
            runs(&[("`", "code+marker"), ("x", "code"), ("`", "code+marker")])
        );
        assert_eq!(
            drawn("``a`b``"),
            runs(&[
                ("``", "code+marker"),
                ("a`b", "code"),
                ("``", "code+marker")
            ])
        );
    }

    #[test]
    fn a_heading_is_one_run_with_its_hashes_faded() {
        assert_eq!(
            drawn("# h"),
            runs(&[("#", "heading+marker"), (" h", "heading")])
        );
        assert_eq!(
            drawn("## two ##\nplain"),
            runs(&[
                ("##", "heading+marker"),
                (" two ", "heading"),
                ("##", "heading+marker"),
            ])
        );
        assert_eq!(drawn("#"), runs(&[("#", "heading+marker")]));
    }

    #[test]
    fn a_link_underlines_its_words_and_fades_its_address() {
        assert_eq!(
            drawn("[t](u)"),
            runs(&[("[", "marker"), ("t", "link"), ("](u)", "marker")])
        );
        assert_eq!(
            drawn("see https://x.y now"),
            runs(&[("https://x.y", "link")])
        );
        assert_eq!(drawn("![alt](i.png)"), runs(&[("![alt](i.png)", "marker")]));
    }

    #[test]
    fn a_quote_is_muted_with_each_marker_faded() {
        assert_eq!(
            drawn("> q\n> r"),
            runs(&[
                (">", "quote+marker"),
                (" q\n", "quote"),
                (">", "quote+marker"),
                (" r", "quote"),
            ])
        );
    }

    #[test]
    fn list_markers_are_faded() {
        assert_eq!(drawn("- a"), runs(&[("-", "marker")]));
        assert_eq!(
            drawn("1. a\n2. b"),
            runs(&[("1.", "marker"), ("2.", "marker")])
        );
        assert_eq!(drawn("- [ ] task"), runs(&[("- [ ]", "marker")]));
    }

    #[test]
    fn a_code_block_fades_its_fences_and_styles_nothing_inside() {
        assert_eq!(
            drawn("```rust\n**x**\n```"),
            runs(&[("```rust", "marker"), ("```", "marker")])
        );
    }

    #[test]
    fn nested_markers_style_each_run_with_both() {
        assert_eq!(
            drawn("**a _b_ c**"),
            runs(&[
                ("**", "marker"),
                ("a ", "strong"),
                ("_", "strong+marker"),
                ("b", "strong+emphasis"),
                ("_", "strong+marker"),
                (" c", "strong"),
                ("**", "marker"),
            ])
        );
        assert_eq!(
            drawn("[**t**](u)"),
            runs(&[
                ("[", "marker"),
                ("**", "link+marker"),
                ("t", "strong+link"),
                ("**", "link+marker"),
                ("](u)", "marker"),
            ])
        );
    }

    #[test]
    fn an_unclosed_marker_styles_nothing() {
        assert_eq!(drawn("**bold"), runs(&[]));
        assert_eq!(drawn("`x"), runs(&[]));
        assert_eq!(drawn("[t](u"), runs(&[]));
        assert_eq!(
            drawn("_a **b_"),
            runs(&[("_", "marker"), ("a **b", "emphasis"), ("_", "marker")])
        );
    }

    #[test]
    fn text_before_a_span_may_be_any_characters() {
        assert_eq!(
            drawn("æøå 🙂 **b** `ü`"),
            runs(&[
                ("**", "marker"),
                ("b", "strong"),
                ("**", "marker"),
                ("`", "code+marker"),
                ("ü", "code"),
                ("`", "code+marker"),
            ])
        );
        let text = "> 🙂 _ø_\n- ✓ [é](ü)\n# Ω";
        for span in spans(text) {
            assert!(text.is_char_boundary(span.range.start), "{span:?}");
            assert!(text.is_char_boundary(span.range.end), "{span:?}");
        }
    }

    #[test]
    fn quotes_nested_deep_are_marked_once_each() {
        let text = ">".repeat(30) + " x";
        let spans = spans(&text);
        assert_eq!(spans.len(), 2, "{spans:?}");
    }

    /// The time this thread has run, without its waits for a processor.
    #[cfg(unix)]
    fn thread_time() -> Duration {
        rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime)
            .try_into()
            .expect("a thread's time is not negative")
    }

    /// Elapsed time, where the thread's own is not read: a busy machine can
    /// fail the bound there.
    #[cfg(not(unix))]
    fn thread_time() -> Duration {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed()
    }

    /// The fastest of three runs, in processor time: on a busy machine every run longer than one
    /// turn on the processor also waits, so elapsed time would fail a bound.
    fn fastest(text: &str) -> Duration {
        (0..3)
            .map(|_| {
                let started = thread_time();
                let _ = spans(text);
                thread_time() - started
            })
            .min()
            .expect("three runs")
    }

    #[test]
    fn deeply_nested_quotes_and_lists_are_left_unstyled_at_once() {
        let quotes = ">".repeat(8_000);
        let inline_items = "- ".repeat(4_000);
        let indented: String = (0..89)
            .map(|i| format!("{}- x\n", "  ".repeat(i)))
            .collect();
        let mixed = "> - ".repeat(2_000);
        for text in [quotes, inline_items, indented, mixed] {
            assert!(spans(&text).is_empty());
            let took = fastest(&text);
            assert!(took < Duration::from_millis(50), "took {took:?}");
        }
    }

    #[test]
    fn interleaved_emphasis_marks_are_left_unstyled_at_once() {
        for text in ["*_".repeat(4_000), "*_*_*_*_*_*_*_*_\n".repeat(500)] {
            assert!(spans(&text).is_empty());
            let took = fastest(&text);
            assert!(took < Duration::from_millis(50), "took {took:?}");
        }
        let under = "*_".repeat(1_900);
        assert!(!spans(&under).is_empty());
        let took = fastest(&under);
        assert!(took < Duration::from_millis(50), "took {took:?}");
    }

    #[test]
    fn nesting_just_under_the_bound_is_still_styled_and_cheap() {
        let quotes = ">".repeat(32) + " x";
        assert!(!spans(&quotes).is_empty());
        let items: String = (0..32)
            .map(|i| format!("{}- x\n", "  ".repeat(i)))
            .collect();
        assert!(!spans(&items).is_empty());
        for text in [quotes, items] {
            let took = fastest(&text);
            assert!(took < Duration::from_millis(50), "took {took:?}");
        }
    }

    /// Only where the thread's own time is read: elapsed time on a shared
    /// machine is no measure of this.
    #[cfg(unix)]
    #[test]
    fn two_thousand_lines_are_styled_well_within_a_keystroke() {
        let block = "# Heading\n\
            - an item with **bold**, _it_ and `code`\n\
            1. a [link](https://example.com) and https://x.y\n\
            > a quote with **more** words in it\n\
            plain words that go on for a while without any Markdown at all\n";
        let text = block.repeat(400);
        assert_eq!(text.lines().count(), 2_000);
        assert!(!spans(&text).is_empty());
        let took = fastest(&text);
        eprintln!("2,000 lines styled in {took:?}");
        assert!(took < Duration::from_millis(100), "took {took:?}");
    }
}
