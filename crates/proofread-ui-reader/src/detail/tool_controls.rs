use super::*;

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

pub(super) const OPEN_IN_EDITOR: &str = "Open in editor";

impl ReviewDetail {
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

    /// Whether the file being read can be opened in the reviewer's editor.
    pub fn set_editor(&mut self, is_offered: bool, cx: &mut Context<Self>) {
        if self.editor_is_offered != is_offered {
            self.editor_is_offered = is_offered;
            cx.notify();
        }
    }

    /// What is said of the file that was last opened there. It stays until
    /// another one is read.
    pub fn set_editor_note(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        let note = note.map(|note| (self.selected_file_id(), note));
        if self.editor_note != note {
            self.editor_note = note;
            cx.notify();
        }
    }

    pub(super) fn editor_note(&self) -> Option<String> {
        let (file, note) = self.editor_note.as_ref()?;
        (*file == self.selected_file_id()).then(|| note.clone())
    }

    pub(super) fn render_editor_control(&self, cx: &mut Context<Self>) -> Option<Button> {
        let owner = self.owner.clone();
        let control = Button::new("proofread-open-in-editor")
            .icon(Icon::new(IconName::ExternalLink))
            .small()
            .ghost()
            .flex_shrink_0()
            .accessibility_label(OPEN_IN_EDITOR)
            .tooltip("Open this file in your editor \u{b7} press Ctrl+Shift+E")
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(DetailAsk {
                    review: owner.clone(),
                    event: DetailEvent::OpenInEditor,
                });
            }));
        self.editor_is_offered.then_some(control)
    }

    pub(super) fn render_follow_control(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let follow = self.follow?;
        let following = follow.following;
        let owner = self.owner.clone();
        Some(
            Button::new("proofread-follow-file")
                .icon(Icon::new(IconName::ListTree))
                .small()
                .ghost()
                .flex_shrink_0()
                .selected(following)
                .accessibility_label(if following {
                    "Return to review"
                } else {
                    "Follow this file"
                })
                .tooltip(if following {
                    "Return to the comparison and position you left"
                } else {
                    "Show this file's history across commits"
                })
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.emit(DetailAsk {
                        review: owner.clone(),
                        event: DetailEvent::FollowFile,
                    });
                }))
                .into_any_element(),
        )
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
