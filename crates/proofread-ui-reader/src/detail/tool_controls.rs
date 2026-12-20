use super::*;
use gpui_kit::prelude::FluentBuilder as _;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolChoice {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ToolChoices {
    tools: Vec<ToolChoice>,
    selected: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FollowControl {
    pub following: bool,
}

/// The reviewer's editor, once one is chosen.
#[derive(Clone)]
pub struct EditorControl {
    /// Why the file being read cannot be opened there.
    pub unavailable: Option<String>,
    /// Its key is shown.
    pub action: &'static dyn gpui_kit::Action,
}

pub(super) const OPEN_IN_EDITOR: &str = "Open in editor";

impl ReviewDetail {
    pub(super) fn follow_button(&self, path: &str, detail: &Entity<Self>) -> Option<Button> {
        let control = self.follow?;
        if control.following {
            return None;
        }
        let detail = detail.clone();
        let owner = self.owner.clone();
        let path = path.to_owned();
        Some(
            Button::new(ElementId::Name(
                format!("proofread-follow-file/{path}").into(),
            ))
            .icon(Icon::new(IconName::RotateCcwClock))
            .small()
            .ghost()
            .flex_shrink_0()
            .accessibility_label(format!("Follow {path} through history"))
            .tooltip("Show this file's history across commits")
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                detail.update(cx, |_, cx| {
                    cx.emit(DetailAsk {
                        review: owner.clone(),
                        event: DetailEvent::FollowFile(Some(path.clone())),
                    });
                });
            }),
        )
    }

    pub fn set_tool_choices(
        &mut self,
        tools: Vec<ToolChoice>,
        selected: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let choices = ToolChoices { tools, selected };
        if self.tool_choices != choices {
            self.tool_choices = choices;
            cx.notify();
        }
    }

    pub fn set_file_notes(&mut self, notes: FileNotes, cx: &mut Context<Self>) {
        if self.file_notes != notes {
            self.file_notes = notes;
            cx.notify();
        }
    }

    pub fn follow(&self) -> Option<FollowControl> {
        self.follow
    }

    pub fn set_follow(&mut self, follow: Option<FollowControl>, cx: &mut Context<Self>) {
        if self.follow != follow {
            self.follow = follow;
            cx.notify();
        }
    }

    pub fn set_editor(&mut self, editor: Option<EditorControl>, cx: &mut Context<Self>) {
        let reason = |editor: &Option<EditorControl>| {
            editor.as_ref().map(|editor| editor.unavailable.clone())
        };
        if reason(&self.editor) != reason(&editor) {
            self.editor = editor;
            cx.notify();
        }
    }

    /// What is said of a file that was opened in the editor, or of no file. It
    /// stays as long as the comparison.
    pub fn set_editor_note(
        &mut self,
        file: Option<FileId>,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let before = match note.clone() {
            Some(note) => self.editor_notes.insert(file, note),
            None => self.editor_notes.remove(&file),
        };
        if before != note {
            cx.notify();
        }
    }

    pub fn set_covered(&mut self, is_covered: bool) {
        self.is_covered = is_covered;
    }

    fn note_of_shown_file(&self) -> Option<String> {
        self.editor_notes.get(&self.selected_file_id()).cloned()
    }

    pub(super) fn editor_note(&self) -> Option<String> {
        self.note_of_shown_file().filter(|_| !self.is_covered)
    }

    /// For its owner to say, when it is not said here.
    pub fn undrawn_editor_note(&self) -> Option<String> {
        self.note_of_shown_file()
            .filter(|_| self.is_covered || !self.draws_the_bar())
    }

    pub(super) fn render_editor_control(&self, cx: &mut Context<Self>) -> Option<Button> {
        let owner = self.owner.clone();
        let EditorControl {
            unavailable,
            action,
        } = self.editor.clone()?;
        let control = Button::new("proofread-open-in-editor")
            .icon(Icon::new(IconName::ExternalLink))
            .small()
            .ghost()
            .flex_shrink_0()
            .accessibility_label(OPEN_IN_EDITOR)
            .disabled(unavailable.is_some())
            .map(|button| match unavailable {
                Some(reason) => button.tooltip(reason),
                None => button.tooltip_with_action(
                    "Open this file in your editor",
                    action,
                    Some(WORKSPACE_KEY_CONTEXT),
                ),
            })
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(DetailAsk {
                    review: owner.clone(),
                    event: DetailEvent::OpenInEditor,
                });
            }));
        Some(control)
    }

    pub(super) fn render_return_to_review(&self, cx: &mut Context<Self>) -> Option<Button> {
        if !self.follow?.following {
            return None;
        }
        let owner = self.owner.clone();
        Some(
            Button::new("proofread-return-from-history")
                .icon(Icon::new(IconName::ArrowLeft))
                .small()
                .ghost()
                .flex_shrink_0()
                .accessibility_label("Return to review")
                .tooltip("Return to the comparison and position you left")
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.emit(DetailAsk {
                        review: owner.clone(),
                        event: DetailEvent::ReturnToReview,
                    });
                })),
        )
    }

    /// How many comparison tools the row offers beside the View menu.
    pub fn tools_offered(&self) -> usize {
        let ToolChoices { tools, .. } = &self.tool_choices;
        if tools.is_empty() { 0 } else { tools.len() + 1 }
    }

    pub(super) fn render_comparison_tools(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let ToolChoices { tools, selected } = &self.tool_choices;
        // A plugin tool that is selected stays in the chooser even when the
        // comparison on screen offers none, so the way back to the built-in
        // tool is always drawn.
        if (tools.is_empty() && selected.is_none()) || self.comparison.is_none() {
            return None;
        }
        let theme = cx.theme();
        // The options in the order they are drawn: the built-in text tool
        // (`None`), then each plugin's.
        let mut offered = vec![None];
        offered.extend(tools.iter().map(|tool| Some(tool.id.clone())));
        let intents = std::rc::Rc::clone(&self.plugin_intents);
        let mut group = ToggleGroup::new("proofread-comparison-tools")
            .segmented()
            .single()
            .outline()
            .small()
            .on_click(move |checks, _, cx| {
                if let Some(tool) = crate::chosen::pressed(checks).and_then(|at| offered.get(at)) {
                    intents(PluginIntent::ToolSelected(tool.clone()), cx);
                }
            });
        group = group.child(crate::chosen::option(
            Toggle::new("proofread-comparison-tool-text")
                .label("Text")
                .tooltip("Show the changes as text, with the built-in comparison tool"),
            selected.is_none(),
            theme,
        ));
        for tool in tools {
            let id = &tool.id;
            group = group.child(crate::chosen::option(
                Toggle::new(format!("proofread-comparison-tool/{id}"))
                    .label(tool.title.clone())
                    .tooltip(format!(
                        "Show the changes with the {} comparison tool",
                        tool.title
                    )),
                selected.as_deref() == Some(id.as_str()),
                theme,
            ));
        }
        Some(
            crate::chosen::keeps_keyboard(div().id("proofread-comparison-tool-selector"))
                .role(Role::Group)
                .test_support()
                .aria_label("Show as")
                .flex_shrink_0()
                .child(group)
                .into_any_element(),
        )
    }
}
