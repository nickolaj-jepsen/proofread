use gpui_kit::base::text::MarkdownExtensions;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, ElementId, ImageCacheError, ImageSource, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StyleRefinement, Styled as _, Window, div,
};
use proofread_markdown_edit::Part;

/// A comment's words, with each change it suggests shown against `replaced`, the
/// lines the comment is about, where those are known.
pub fn comment_with_suggestions(
    key: &str,
    body: &str,
    replaced: Option<&[String]>,
    cx: &App,
) -> AnyElement {
    let parts = proofread_markdown_edit::parts(body);
    if let [Part::Words(words)] = parts.as_slice() {
        return comment_body(ElementId::Name(key.to_owned().into()), words);
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .children(parts.iter().enumerate().map(|(index, part)| {
            let key = format!("{key}/{index}");
            match part {
                Part::Words(words) => comment_body(ElementId::Name(key.into()), words),
                Part::Suggestion(lines) => crate::suggestion::render(&key, replaced, lines, cx),
            }
        }))
        .into_any_element()
}

/// The words are someone else's and may be anything, so drawing them reaches
/// nowhere.
///
/// Words nested deep enough to cost the Markdown parser dearly are shown as
/// the plain text they were written as.
pub fn comment_body(id: impl Into<ElementId>, body: &str) -> AnyElement {
    let id = id.into();
    if proofread_markdown_edit::too_costly(body) {
        return div()
            .id(id)
            .whitespace_normal()
            .child(SharedString::from(body.to_owned()))
            .into_any_element();
    }
    TextView::markdown(id, line_breaks_kept(body))
        .style(
            TextViewStyle::default()
                .code_block(StyleRefinement::default().text_size(proofread_theme::SMALL)),
        )
        .markdown_extensions(MarkdownExtensions::default().raw_html(false))
        .image_source(|_| {
            ImageSource::from(|_: &mut Window, _: &mut App| {
                Some(Err(ImageCacheError::Asset(
                    "images in a comment are not fetched".into(),
                )))
            })
        })
        .link(|link, _| is_web_address(&link.url).then(|| link.clone()))
        .link_tooltip(|address, window, cx| Tooltip::new(address.clone()).build(window, cx))
        .into_any_element()
}

fn is_web_address(address: &str) -> bool {
    ["https://", "http://"].iter().any(|scheme| {
        address
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })
}

/// A forge draws a comment's line break as a line break, where Markdown alone
/// joins the two lines into one.
fn line_breaks_kept(body: &str) -> String {
    let mut kept = String::with_capacity(body.len() + body.len() / 16);
    let mut fence: Option<(char, usize)> = None;
    let mut lines = body.split('\n').peekable();
    while let Some(line) = lines.next() {
        let text = line.strip_suffix('\r').unwrap_or(line);
        let was_fenced = fence.is_some();
        let marker = proofread_markdown_edit::fence(text);
        match (fence, marker) {
            (None, Some(opened)) => fence = Some(opened),
            (Some((mark, length)), Some((closing, run)))
                if closing == mark
                    && run >= length
                    && text.trim_start().trim_start_matches(mark).trim().is_empty() =>
            {
                fence = None;
            }
            _ => {}
        }
        let next_has_words = lines.peek().is_some_and(|next| !next.trim().is_empty());
        let breaks = !was_fenced && fence.is_none() && !text.trim().is_empty() && next_has_words;
        kept.push_str(text);
        if breaks && !text.ends_with("  ") && !text.ends_with('\\') {
            kept.push_str("  ");
        }
        if text.len() != line.len() {
            kept.push('\r');
        }
        if lines.peek().is_some() {
            kept.push('\n');
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::{comment_body, is_web_address, line_breaks_kept};
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn deeply_nested_words_are_shown_as_plain_text_not_parsed(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let body = "- ".repeat(2_000) + "deep";
        let window = cx.add_empty_window();
        window.draw(
            gpui_kit::Point::default(),
            gpui_kit::size(
                gpui_kit::AvailableSpace::MaxContent,
                gpui_kit::AvailableSpace::MaxContent,
            ),
            |_, _| comment_body("words", &body),
        );
        window.update(|window, _| {
            assert!(
                gpui_kit::base::test_support::texts(window).is_empty(),
                "the Markdown path paints text components; the plain path paints none"
            );
        });
    }

    #[test]
    fn a_line_break_inside_a_paragraph_is_kept_as_a_break() {
        assert_eq!(
            line_breaks_kept("Options:\na) one reader\nb) two readers"),
            "Options:  \na) one reader  \nb) two readers",
            "a forge draws each line of a comment on its own line"
        );
        assert_eq!(
            line_breaks_kept("First paragraph.\n\nSecond paragraph.\n"),
            "First paragraph.\n\nSecond paragraph.\n",
            "a blank line already ends a paragraph, and a last line has nothing to break before"
        );
        assert_eq!(
            line_breaks_kept("one\r\ntwo"),
            "one  \r\ntwo",
            "the break is marked before the line's own ending"
        );
        assert_eq!(
            line_breaks_kept("already  \nmarked\\\nhere"),
            "already  \nmarked\\\nhere",
            "a break the writer marked is not marked twice"
        );
    }

    #[test]
    fn fenced_code_keeps_its_lines_as_they_were_written() {
        let body = "Try:\n```rust\nlet a = 1;\nlet b = 2;\n```\nand then\nthis";
        assert_eq!(
            line_breaks_kept(body),
            "Try:  \n```rust\nlet a = 1;\nlet b = 2;\n```\nand then  \nthis",
            "no spaces are added to code or to the fence's own lines"
        );
        // A shorter run, or the other character, does not close the fence.
        let body = "````\n```\nstill code\n~~~\nstill code\n````\nwords\nmore";
        assert_eq!(
            line_breaks_kept(body),
            "````\n```\nstill code\n~~~\nstill code\n````\nwords  \nmore"
        );
    }

    #[test]
    fn only_a_web_address_is_a_link() {
        for address in [
            "https://example.com/a",
            "http://example.com",
            "HTTPS://EXAMPLE.COM",
        ] {
            assert!(is_web_address(address), "{address}");
        }
        for address in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:grace@example.com",
            "ssh://host/path",
            "/relative/path",
            "#heading",
            "https",
            "",
        ] {
            assert!(!is_web_address(address), "{address}");
        }
    }
}
