mod markdown;
mod styled;

pub use markdown::comment_body;

use gpui_kit::component::input::{Enter, IndentInline, OutdentInline, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext as _, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Window, div,
};

pub const MIN_ROWS: usize = 3;
pub const MAX_ROWS: usize = 15;

/// A text field that writes Markdown: a Kit `Textarea` whose keys know the
/// Markdown under the cursor. Enter on a list item starts the next item.
///
/// The field's state is an ordinary `TextareaState`, made by [`MarkdownField::state`];
/// its owner subscribes to its `InputEvent`s as to any text field's, and every
/// change the field makes reaches it as an `InputEvent::Change`.
#[derive(IntoElement)]
pub struct MarkdownField {
    state: Entity<TextareaState>,
    tab_moves_focus: bool,
    textarea: Textarea,
}

impl MarkdownField {
    /// The state of every Markdown field: holds `text`, shows `placeholder` while
    /// it is empty, grows with what is written from [`MIN_ROWS`] to [`MAX_ROWS`] lines,
    /// and draws its Markdown styled with the markers faded.
    pub fn state(
        placeholder: impl Into<SharedString>,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TextareaState> {
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(MIN_ROWS, MAX_ROWS)
                .placeholder(placeholder)
                .default_value(text)
        });
        styled::keep_styled(&state, cx);
        state
    }

    pub fn new(state: &Entity<TextareaState>) -> Self {
        Self {
            state: state.clone(),
            tab_moves_focus: false,
            textarea: Textarea::new(state),
        }
    }

    pub fn accessibility_id(mut self, id: impl Into<SharedString>) -> Self {
        self.textarea = self.textarea.accessibility_id(id);
        self
    }

    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.textarea = self.textarea.aria_label(label);
        self
    }

    /// Tab and Shift+Tab move the keyboard to the next and the previous control
    /// and write no indent, except on a list item, which they indent and outdent.
    pub fn tab_moves_focus(mut self) -> Self {
        self.tab_moves_focus = true;
        self
    }
}

impl RenderOnce for MarkdownField {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let state = self.state;
        let tab_moves_focus = self.tab_moves_focus;
        let (indent_state, outdent_state) = (state.clone(), state.clone());
        // Ahead of the Textarea's own Enter, which would insert a bare line break.
        // Ctrl+Enter and Shift+Enter pass through untouched.
        div()
            .capture_action(move |enter: &Enter, window, cx| {
                if !enter.secondary && !enter.shift && edit_on_enter(&state, window, cx) {
                    cx.stop_propagation();
                }
            })
            .capture_action(move |_: &IndentInline, window, cx| {
                if edit_on_tab(&indent_state, true, window, cx) {
                    cx.stop_propagation();
                } else if tab_moves_focus {
                    window.focus_next(cx);
                    cx.stop_propagation();
                }
            })
            .capture_action(move |_: &OutdentInline, window, cx| {
                if edit_on_tab(&outdent_state, false, window, cx) {
                    cx.stop_propagation();
                } else if tab_moves_focus {
                    window.focus_prev(cx);
                    cx.stop_propagation();
                }
            })
            .child(self.textarea)
    }
}

/// Indents or outdents the list items under the selection, if they are.
fn edit_on_tab(
    state: &Entity<TextareaState>,
    deeper: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    state.update(cx, |state, cx| {
        if !state.is_editable() || state.is_composing() || state.selections().len() > 1 {
            return false;
        }
        let (text, selection) = (state.value(), state.selected_range());
        let edit = if deeper {
            proofread_markdown_edit::on_indent(&text, selection)
        } else {
            proofread_markdown_edit::on_outdent(&text, selection)
        };
        let Some(edit) = edit else {
            return false;
        };
        apply(state, edit, window, cx);
        true
    })
}

fn apply(
    state: &mut TextareaState,
    edit: proofread_markdown_edit::Edit,
    window: &mut Window,
    cx: &mut gpui_kit::Context<TextareaState>,
) {
    if !edit.range.is_empty() || !edit.insert.is_empty() {
        state.set_selected_range(edit.range, cx);
        state.replace(edit.insert, window, cx);
    }
    state.set_selected_range(edit.anchor..edit.cursor, cx);
}

/// Makes the edit Enter makes in Markdown, if it makes one other than a line break.
fn edit_on_enter(state: &Entity<TextareaState>, window: &mut Window, cx: &mut App) -> bool {
    state.update(cx, |state, cx| {
        if !state.is_editable()
            || state.is_composing()
            || state.selections().len() > 1
            || !state.selected_range().is_empty()
        {
            return false;
        }
        let Some(edit) = proofread_markdown_edit::on_enter(&state.value(), state.cursor()) else {
            return false;
        };
        apply(state, edit, window, cx);
        true
    })
}
