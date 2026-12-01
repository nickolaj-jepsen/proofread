//! The diff bar's two controls that act on what the region shows: the chooser
//! of the comparison tool, drawn only where more than one tool is offered, and
//! the control that follows the selected file through history.

use proofread_extensions::ComparisonToolSelection;

use super::*;

/// The follow-a-file control as the workspace offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FollowControl {
    /// Whether the file's history is open now, so the control leaves it.
    pub(crate) following: bool,
}

impl ReviewDetail {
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
        let (tools, selection) = {
            let host = self.extensions.read(cx);
            (host.comparison_tools(), host.comparison_selection())
        };
        // A plugin tool that is selected stays in the chooser even when the
        // comparison on screen offers none, so the way back to the built-in
        // tool is always drawn.
        if (tools.is_empty() && selection == ComparisonToolSelection::Text)
            || self.comparison.is_none()
        {
            return None;
        }
        let theme = cx.theme();
        let extensions = self.extensions.clone();
        let choose = move |selection: ComparisonToolSelection, cx: &mut App| {
            extensions.update(cx, |host, cx| host.select_comparison_tool(selection, cx));
        };
        let mut group =
            gpui_kit::component::button::ButtonGroup::new("proofread-comparison-tools").compact();
        group = group.child({
            let choose = choose.clone();
            crate::chosen::chosen(
                Button::new("proofread-comparison-tool-text")
                    .xsmall()
                    .label("Text")
                    .tooltip("Show the changes as text, with the built-in comparison tool"),
                selection == ComparisonToolSelection::Text,
                theme,
            )
            .on_click(move |_, _, cx| choose(ComparisonToolSelection::Text, cx))
        });
        for tool in tools {
            let id = tool.id().to_owned();
            let selected = selection.contribution() == Some(tool.id());
            let choose = choose.clone();
            group = group.child(
                crate::chosen::chosen(
                    Button::new(format!("proofread-comparison-tool/{id}"))
                        .xsmall()
                        .label(tool.title().to_owned())
                        .tooltip(format!(
                            "Show the changes with the {} comparison tool",
                            tool.title()
                        )),
                    selected,
                    theme,
                )
                .on_click(move |_, _, cx| {
                    choose(
                        ComparisonToolSelection::Plugin {
                            contribution: id.clone(),
                        },
                        cx,
                    )
                }),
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
