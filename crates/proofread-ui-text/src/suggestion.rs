use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, ElementId, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, div,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Kept,
    Removed,
    Added,
}

/// The lines as a change: the ones both share at the start and the end are
/// kept, and what is between goes and comes.
fn change<'a>(before: &'a [String], after: &[&'a str]) -> Vec<(Line, &'a str)> {
    let same = |pair: &(&String, &&str)| pair.0.as_str() == *pair.1;
    let head = before.iter().zip(after).take_while(same).count();
    let most = before.len().min(after.len()) - head;
    let tail = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take(most)
        .take_while(same)
        .count();
    let kept = |lines: &'a [String]| lines.iter().map(|line| (Line::Kept, line.as_str()));
    kept(&before[..head])
        .chain(
            before[head..before.len() - tail]
                .iter()
                .map(|line| (Line::Removed, line.as_str())),
        )
        .chain(
            after[head..after.len() - tail]
                .iter()
                .map(|line| (Line::Added, *line)),
        )
        .chain(kept(&before[before.len() - tail..]))
        .collect()
}

pub(crate) fn render(
    key: &str,
    replaced: Option<&[String]>,
    lines: &[&str],
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rows = match replaced {
        Some(before) => change(before, lines),
        None => lines.iter().map(|line| (Line::Added, *line)).collect(),
    };
    let text = lines.join("\n");
    let said = match replaced {
        Some(before) => format!(
            "Suggested change: {text}, in place of: {}",
            before.join("\n")
        ),
        None => format!("Suggested change: {text}"),
    };
    let (added, removed) = (theme.success.opacity(0.12), theme.danger.opacity(0.12));
    div()
        .id(ElementId::Name(format!("{key}/suggestion").into()))
        .role(Role::Group)
        .test_support()
        .aria_label(said)
        .flex()
        .flex_col()
        .min_w_0()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .pl(proofread_theme::INSET_WITHIN)
                .border_b_1()
                .border_color(theme.border)
                .text_size(proofread_theme::SMALL)
                .child(if lines.is_empty() {
                    "Suggests removing the lines"
                } else {
                    "Suggested change"
                })
                .child(
                    Button::new(ElementId::Name(format!("{key}/copy").into()))
                        .small()
                        .ghost()
                        .label("Copy")
                        .accessibility_label("Copy the suggested lines")
                        .on_click(move |_: &ClickEvent, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .py_1()
                .font_family(theme.mono_font_family.clone())
                .text_size(proofread_theme::SMALL)
                .children(rows.into_iter().map(|(kind, line)| {
                    let (mark, fill) = match kind {
                        Line::Kept => ("", None),
                        Line::Removed => ("−", Some(removed)),
                        Line::Added => ("+", Some(added)),
                    };
                    let row = div()
                        .flex()
                        .min_w_0()
                        .px(proofread_theme::INSET_WITHIN)
                        .gap_2()
                        .child(div().flex_none().w_2().child(mark))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .whitespace_normal()
                                .child(line.to_owned()),
                        );
                    match fill {
                        Some(fill) => row.bg(fill),
                        None => row,
                    }
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Line, change};

    #[test]
    fn only_the_lines_that_differ_go_and_come() {
        let before = ["a", "b", "c"].map(str::to_owned);
        assert_eq!(
            change(&before, &["a", "x", "y", "c"]),
            [
                (Line::Kept, "a"),
                (Line::Removed, "b"),
                (Line::Added, "x"),
                (Line::Added, "y"),
                (Line::Kept, "c"),
            ]
            .as_slice()
        );
        assert!(
            change(&before, &[])
                .iter()
                .all(|(kind, _)| *kind == Line::Removed)
        );
        let twice = ["a", "a"].map(str::to_owned);
        assert_eq!(
            change(&twice, &["a"]),
            [(Line::Kept, "a"), (Line::Removed, "a")].as_slice(),
            "a line is not counted at both ends"
        );
    }
}
