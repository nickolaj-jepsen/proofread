use gpui_kit::component::input::{TextDecoration, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{App, Context, Entity, FontStyle, FontWeight, HighlightStyle, UnderlineStyle, px};
use proofread_markdown_edit::Style;

/// How much a marker fades from the muted text colour.
const MARKER_FADE: f32 = 0.25;

/// Keeps the field's Markdown styled: again whenever its text changes, by typing
/// or by being put in place, and in the colours of the theme in use.
pub(crate) fn keep_styled(state: &Entity<TextareaState>, cx: &mut App) {
    state.update(cx, |state, cx| {
        restyle(state, cx);
        cx.observe_global::<Theme>(restyle).detach();
    });
    let mut styled_text = Some(state.read(cx).text().clone());
    cx.observe(state, move |state, cx| {
        let text = state.read(cx).text().clone();
        if styled_text.as_ref() != Some(&text) {
            styled_text = Some(text);
            state.update(cx, restyle);
        }
    })
    .detach();
}

fn restyle(state: &mut TextareaState, cx: &mut Context<TextareaState>) {
    let theme = cx.theme();
    let decorations = proofread_markdown_edit::spans(&state.value())
        .into_iter()
        .map(|span| TextDecoration::new(span.range, look(span.style, theme)))
        .collect();
    state.set_decorations(decorations, cx);
}

fn look(style: Style, theme: &Theme) -> HighlightStyle {
    let mut look = HighlightStyle::default();
    if style.strong || style.heading {
        look.font_weight = Some(FontWeight::BOLD);
    }
    if style.emphasis {
        look.font_style = Some(FontStyle::Italic);
    }
    if style.code {
        look.background_color = Some(theme.foreground.opacity(proofread_theme::CODE_TINT));
    }
    if style.quote {
        look.color = Some(theme.muted_foreground);
    }
    if style.marker {
        look.color = Some(theme.muted_foreground);
        look.fade_out = Some(MARKER_FADE);
    } else if style.link {
        look.color = Some(theme.link);
        look.underline = Some(UnderlineStyle {
            thickness: px(1.), // house-lint: allow raw-px an underline is a hairline at any zoom
            color: Some(theme.link),
            wavy: false,
        });
    }
    look
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::TextareaState;
    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
    use gpui_kit::{Entity, FontWeight, HighlightStyle, TestAppContext, VisualTestContext};

    use crate::MarkdownField;

    fn field<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<TextareaState>, &'a mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let window = cx.add_empty_window();
        let state =
            window.update(|window, cx| MarkdownField::state("", text.to_owned(), window, cx));
        window.run_until_parked();
        (state, window)
    }

    /// How the byte at `at` is drawn.
    fn style_at(
        state: &Entity<TextareaState>,
        at: usize,
        cx: &mut VisualTestContext,
    ) -> HighlightStyle {
        state.read_with(cx, |state, _| {
            state
                .decorations()
                .iter()
                .find(|decoration| decoration.range.contains(&at))
                .map(|decoration| decoration.style)
                .unwrap_or_default()
        })
    }

    fn assert_bold_between_faded_markers(
        state: &Entity<TextareaState>,
        cx: &mut VisualTestContext,
    ) {
        let faded = cx.update(|_, cx| cx.theme().muted_foreground);
        assert_eq!(style_at(state, 3, cx).font_weight, Some(FontWeight::BOLD));
        for marker in [0, 7] {
            assert_eq!(
                style_at(state, marker, cx).color,
                Some(faded),
                "at {marker}"
            );
        }
    }

    #[gpui_kit::test]
    fn typed_markdown_is_styled(cx: &mut TestAppContext) {
        let (state, cx) = field("", cx);
        cx.update(|window, cx| state.update(cx, |state, cx| state.replace("**bold**", window, cx)));
        cx.run_until_parked();
        assert_bold_between_faded_markers(&state, cx);
    }

    #[gpui_kit::test]
    fn the_text_a_field_starts_with_is_styled(cx: &mut TestAppContext) {
        let (state, cx) = field("**bold**", cx);
        assert_bold_between_faded_markers(&state, cx);
    }

    #[gpui_kit::test]
    fn text_put_in_place_of_the_words_is_styled(cx: &mut TestAppContext) {
        let (state, cx) = field("plain", cx);
        cx.update(|window, cx| {
            state.update(cx, |state, cx| state.set_value("**bold**", window, cx))
        });
        cx.run_until_parked();
        assert_bold_between_faded_markers(&state, cx);
    }

    #[gpui_kit::test]
    fn the_markers_take_the_colours_of_the_theme_in_use(cx: &mut TestAppContext) {
        let (state, cx) = field("**bold**", cx);
        let light = style_at(&state, 0, cx).color;
        cx.update(|window, cx| Theme::change(ThemeMode::Dark, Some(window), cx));
        cx.run_until_parked();
        assert_ne!(style_at(&state, 0, cx).color, light);
        assert_bold_between_faded_markers(&state, cx);
    }
}
