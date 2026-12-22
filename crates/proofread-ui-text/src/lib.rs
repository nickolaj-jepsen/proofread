pub mod card;
mod markdown;
mod styled;
mod suggestion;

pub use markdown::{comment_body, comment_with_suggestions};
pub use proofread_markdown_edit::excerpt;

use gpui_kit::base::SelectableText;
use gpui_kit::component::input::{
    Enter, IndentInline, OutdentInline, Paste, Textarea, TextareaState,
};
use gpui_kit::{
    App, AppContext as _, Div, ElementId, Entity, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
};
use proofread_markdown_edit::Mark;

/// Plain words that can be selected and copied, in one drag with the words
/// around them. A key among its siblings names them.
pub fn selectable(key: impl Into<ElementId>, words: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .whitespace_normal()
        .cursor_text()
        .child(SelectableText::new(key, words).in_paint_order())
}

/// The key context of a Markdown field, deeper than any window's, so its keys
/// win over the same keys of the window around it.
pub const KEY_CONTEXT: &str = "ProofreadMarkdownField";

gpui_kit::actions!(proofread_ui_text, [ToggleBold, ToggleItalic, ToggleCode]);

/// Binds the keys of Markdown fields. Call once, with the app's other bindings.
pub fn init(cx: &mut App) {
    // The platform's primary modifier; the Kit binds Ctrl+B/E to cursor moves on macOS.
    let (bold, italic, code) = if cfg!(target_os = "macos") {
        ("cmd-b", "cmd-i", "cmd-e")
    } else {
        ("ctrl-b", "ctrl-i", "ctrl-e")
    };
    cx.bind_keys([
        KeyBinding::new(bold, ToggleBold, Some(KEY_CONTEXT)),
        KeyBinding::new(italic, ToggleItalic, Some(KEY_CONTEXT)),
        KeyBinding::new(code, ToggleCode, Some(KEY_CONTEXT)),
    ]);
}

pub const MIN_ROWS: usize = 3;
pub const MAX_ROWS: usize = 15;

/// A text field that writes Markdown: a Kit `Textarea` whose keys know the
/// Markdown under the cursor.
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
        let (paste_state, bold, italic, code) =
            (state.clone(), state.clone(), state.clone(), state.clone());
        // Ahead of the Textarea's own Enter, which would insert a bare line break.
        div()
            .key_context(KEY_CONTEXT)
            .on_action(move |_: &ToggleBold, window, cx| {
                edit_mark(&bold, Mark::Bold, window, cx);
            })
            .on_action(move |_: &ToggleItalic, window, cx| {
                edit_mark(&italic, Mark::Italic, window, cx);
            })
            .on_action(move |_: &ToggleCode, window, cx| {
                edit_mark(&code, Mark::Code, window, cx);
            })
            .capture_action(move |_: &Paste, window, cx| {
                if link_on_paste(&paste_state, window, cx) {
                    cx.stop_propagation();
                }
            })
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

fn edit_mark(state: &Entity<TextareaState>, mark: Mark, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        if !state.is_editable() || state.is_composing() || state.selections().len() > 1 {
            return;
        }
        let Some(edit) =
            proofread_markdown_edit::toggle(&state.value(), state.selected_range(), mark)
        else {
            return;
        };
        apply(state, edit, window, cx);
    });
}

fn link_on_paste(state: &Entity<TextareaState>, window: &mut Window, cx: &mut App) -> bool {
    let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) else {
        return false;
    };
    state.update(cx, |state, cx| {
        if !state.is_editable() || state.is_composing() || state.selections().len() > 1 {
            return false;
        }
        let Some(edit) =
            proofread_markdown_edit::on_paste(&state.value(), state.selected_range(), &pasted)
        else {
            return false;
        };
        apply(state, edit, window, cx);
        true
    })
}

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
