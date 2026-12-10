//! The diff bar's two controls that act on what the region shows: the chooser
//! of the comparison tool, drawn only where more than one tool is offered, and
//! the control that follows the selected file through history.

use super::*;

/// A comparison tool a loaded plugin offers, as the chooser names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToolChoice {
    /// The contribution's stable identity within its plugin.
    pub(crate) id: String,
    /// The title the chooser shows.
    pub(crate) title: String,
}

/// The tools the chooser offers beside the built-in text tool, and the one
/// that shows the comparison.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ToolChoices {
    tools: Vec<ToolChoice>,
    /// The selected plugin tool's id, or `None` while the built-in text tool
    /// shows the comparison.
    selected: Option<String>,
}

/// The follow-a-file control as the workspace offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FollowControl {
    /// Whether the file's history is open now, so the control leaves it.
    pub(crate) following: bool,
}

impl ReviewDetail {
    /// Say which comparison tools loaded plugins offer, and which one is
    /// selected: a plugin tool's id, or `None` for the built-in text tool.
    pub(crate) fn set_tool_choices(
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

    /// Say what is known of files whose content is not shown yet: why one could
    /// not be read, or that it is being read now.
    pub(crate) fn set_file_notes(&mut self, notes: FileNotes, cx: &mut Context<Self>) {
        if self.file_notes != notes {
            self.file_notes = notes;
            cx.notify();
        }
    }

    /// What the bar offers for following the selected file, as last set.
    pub(crate) fn follow(&self) -> Option<FollowControl> {
        self.follow
    }

    /// Say whether the bar offers to follow the selected file, or to return from
    /// following it.
    pub(crate) fn set_follow(&mut self, follow: Option<FollowControl>, cx: &mut Context<Self>) {
        if self.follow != follow {
            self.follow = follow;
            cx.notify();
        }
    }

    /// The control that opens the selected file's history, or returns from it.
    pub(super) fn render_follow_control(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let follow = self.follow?;
        let following = follow.following;
        Some(
            Button::new("proofread-follow-file")
                .icon(Icon::new(IconName::ListTree))
                .xsmall()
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
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    cx.emit(DetailEvent::FollowFile);
                }))
                .into_any_element(),
        )
    }

    /// The comparison-tool chooser of the bar, after the switches, or nothing
    /// while the built-in text tool is the only one offered.
    ///
    /// The built-in text tool is always present, so the workspace works with no
    /// plugin; a loaded plugin's contributions appear beside it and are chosen
    /// explicitly. The palette offers the same choices.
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
        let mut group =
            gpui_kit::component::button::ButtonGroup::new("proofread-comparison-tools").compact();
        group = group.child(
            proofread_ui_reader::chosen::chosen(
                Button::new("proofread-comparison-tool-text")
                    .xsmall()
                    .label("Text")
                    .tooltip("Show the changes as text, with the built-in comparison tool"),
                selected.is_none(),
                theme,
            )
            .on_click(choose_tool(&self.plugin_intents, None)),
        );
        for tool in tools {
            let id = &tool.id;
            group = group.child(
                proofread_ui_reader::chosen::chosen(
                    Button::new(format!("proofread-comparison-tool/{id}"))
                        .xsmall()
                        .label(tool.title.clone())
                        .tooltip(format!(
                            "Show the changes with the {} comparison tool",
                            tool.title
                        )),
                    selected.as_deref() == Some(id.as_str()),
                    theme,
                )
                .on_click(choose_tool(&self.plugin_intents, Some(id.clone()))),
            );
        }
        Some(
            div()
                .id("proofread-comparison-tool-selector")
                .role(Role::Group)
                .test_support()
                .aria_label("Show as")
                .flex_shrink_0()
                .child(group)
                .into_any_element(),
        )
    }
}

/// What pressing a tool in the chooser does: ask the workspace for that tool, a
/// plugin's by its contribution id or the built-in text tool (`None`).
fn choose_tool(
    intents: &PluginIntents,
    selected: Option<String>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let intents = std::rc::Rc::clone(intents);
    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
        intents(PluginIntent::ToolSelected(selected.clone()), cx)
    }
}
