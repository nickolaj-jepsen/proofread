//! The review outline: the ordered groups a grouping provider supplied.
//!
//! This band is host-owned navigation, not plugin presentation. It shows the
//! provider's groups in the provider's order with their titles and the selected
//! group's explanation, and it requests the same domain navigation a commit row
//! or a key binding does. The band owns its own keyboard scope, so moving among
//! groups never competes with commit selection.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};
use proofread_extensions::GroupingState;
use proofread_review::GroupId;

use crate::identity;
use crate::{GROUPS_KEY_CONTEXT, GROUPS_MAX_HEIGHT};

/// A request from a group row to select one group.
type SelectHandler = Rc<dyn Fn(&GroupId, &mut Window, &mut App)>;

/// A request to move within the selected group's destinations.
type StepHandler = Rc<dyn Fn(isize, &mut Window, &mut App)>;

/// The selected group's destination strip.
///
/// A group may name several comparisons and several files; the strip names the
/// destination the workspace is showing and lets the user reach every other
/// one without leaving the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMemberSpec {
    /// One-based position of the shown destination within the group.
    pub position: usize,
    /// How many destinations the group names.
    pub count: usize,
    /// The shown destination, in domain terms.
    pub label: String,
}

/// What the outline shows for one render.
pub struct GroupsSpec<'a> {
    /// The loaded grouping provider's state for the current review.
    pub state: &'a GroupingState,
    /// The group the user selected, by its stable identity.
    pub selected: Option<&'a GroupId>,
    /// A group whose reference no longer resolves, with the outcome.
    pub problem: Option<&'a str>,
    /// The selected group's shown destination, when a group is selected.
    pub member: Option<&'a GroupMemberSpec>,
    /// Keyboard ownership of the outline.
    pub focus: &'a FocusHandle,
    /// Whether the outline, or anything in it, holds the keyboard.
    pub keyboard: bool,
}

/// The review outline region.
///
/// Its heading is always present once a grouping provider is loaded, so the
/// outline's loading, suspended, empty, and refused states are visible near the
/// object they describe rather than appearing as an unexplained absence. A
/// suspended provider has no review to organize, which is a different fact
/// from a group computation that is still running.
pub fn review_groups(
    spec: GroupsSpec<'_>,
    on_select: impl Fn(&GroupId, &mut Window, &mut App) + 'static,
    on_step_member: impl Fn(isize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let on_select: SelectHandler = Rc::new(on_select);
    let on_step_member: StepHandler = Rc::new(on_step_member);
    let mut band = div()
        .id("proofread-groups")
        .role(Role::Region)
        .test_support()
        .aria_label("Review groups")
        .track_focus(spec.focus)
        .tab_stop(true)
        .key_context(GROUPS_KEY_CONTEXT)
        .flex()
        .flex_col()
        .flex_shrink_0()
        .min_w_0()
        // An inset outline, always reserved so the band never shifts, drawn
        // in the text colour while the outline holds the keyboard.
        .border_2()
        .border_color(crate::theme::focus_outline(spec.keyboard, theme));

    let count = match spec.state {
        GroupingState::Ready { groups, .. } => Some(format!("{} groups", groups.len())),
        _ => None,
    };
    band = band.child(
        div()
            .id("proofread-groups-header")
            .role(Role::Heading)
            .test_support()
            .aria_label("Review groups")
            .flex()
            .items_center()
            .gap_2()
            .h_7()
            .px_3()
            .text_size(crate::theme::SMALL)
            .font_medium()
            .text_color(theme.muted_foreground)
            .child("Review groups")
            .child(div().flex_1())
            .when_some(count, |this, count| {
                this.child(
                    div()
                        .id("proofread-groups-count")
                        .test_support()
                        .aria_label(count.clone())
                        .child(count),
                )
            }),
    );

    if let Some(problem) = spec.problem {
        band = band.child(
            div()
                .id("proofread-groups-problem")
                .role(Role::Alert)
                .test_support()
                .aria_label(problem.to_owned())
                .px_3()
                .py_2()
                .text_size(crate::theme::SMALL)
                .text_color(theme.danger)
                .child(problem.to_owned()),
        );
    }

    match spec.state {
        GroupingState::Unavailable => band.into_any_element(),
        GroupingState::Suspended { .. } => band
            .child(
                div()
                    .id("proofread-groups-suspended")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("No review to organize for this source.")
                    .px_3()
                    .py_2()
                    .text_size(crate::theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child("No review to organize for this source."),
            )
            .into_any_element(),
        GroupingState::Failed { message, .. } => band
            .child(
                div()
                    .id("proofread-groups-error")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(message.clone())
                    .px_3()
                    .py_2()
                    .text_size(crate::theme::SMALL)
                    .text_color(theme.danger)
                    .child(message.clone()),
            )
            .child(
                div()
                    .id("proofread-groups-recovery")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("Fix the plugin's groups or unload it to review without them.")
                    .px_3()
                    .pb_2()
                    .text_size(crate::theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child("Fix the plugin's groups, or unload it to review without them."),
            )
            .into_any_element(),
        GroupingState::Loading { .. } => band
            .child(
                div()
                    .id("proofread-groups-loading")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("Loading review groups…")
                    .px_3()
                    .py_2()
                    .text_size(crate::theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child("Loading review groups…"),
            )
            .into_any_element(),
        GroupingState::Empty { .. } => band
            .child(
                div()
                    .id("proofread-groups-empty")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("This plugin supplied no review groups for this review.")
                    .px_3()
                    .py_2()
                    .text_size(crate::theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child("This plugin supplied no review groups for this review."),
            )
            .into_any_element(),
        GroupingState::Ready { groups, .. } => {
            // The scroll owner wraps its element, so it carries no observed
            // identity of its own; the bounded list around it does.
            let mut rows = div().flex().flex_col().min_w_0();
            for group in groups.groups() {
                let selected = spec.selected == Some(group.id());
                let id = group.id().clone();
                let handler = on_select.clone();
                rows = rows.child(
                    div()
                        .id(identity::group_row(group.id()))
                        .role(Role::ListItem)
                        .test_support()
                        .aria_label(group.title().to_owned())
                        .aria_selected(selected)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_3()
                        .py_2()
                        .when(selected, |this| {
                            this.bg(theme.list_active).text_color(theme.foreground)
                        })
                        .when(!selected, |this| {
                            this.hover(|style| style.bg(theme.list_hover))
                                .text_color(theme.foreground)
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::SMALL)
                                .child(group.title().to_owned()),
                        )
                        .when(selected, |this| {
                            this.when_some(group.explanation(), |this, explanation| {
                                this.child(
                                    div()
                                        .id("proofread-group-explanation")
                                        .role(Role::Label)
                                        .test_support()
                                        .aria_label(explanation.to_owned())
                                        .whitespace_normal()
                                        .text_size(crate::theme::SMALL)
                                        .text_color(theme.muted_foreground)
                                        .child(explanation.to_owned()),
                                )
                            })
                        })
                        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            handler(&id, window, cx);
                        }),
                );
            }
            let mut band = band.child(
                div()
                    .id("proofread-groups-list")
                    .role(Role::Group)
                    .test_support()
                    .aria_label("Review groups")
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .max_h(GROUPS_MAX_HEIGHT)
                    .child(div().overflow_y_scrollbar().child(rows)),
            );
            if let Some(member) = spec.member {
                let position = format!("Destination {} of {}", member.position, member.count);
                let accessible = format!("{position}: {}", member.label);
                let previous = on_step_member.clone();
                let next = on_step_member.clone();
                band = band.child(
                    div()
                        .id("proofread-group-member")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(accessible)
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_size(crate::theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(member_button(
                            "proofread-previous-group-member",
                            IconName::ChevronLeft,
                            "Previous destination",
                            member.position > 1,
                            move |window, cx| previous(-1, window, cx),
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(format!("{position} · {}", member.label)),
                        )
                        .child(member_button(
                            "proofread-next-group-member",
                            IconName::ChevronRight,
                            "Next destination",
                            member.position < member.count,
                            move |window, cx| next(1, window, cx),
                        )),
                );
            }
            band.into_any_element()
        }
        // A state this build does not know is drawn as its heading alone
        // rather than as another state's content.
        _ => band.into_any_element(),
    }
}

/// One compact destination step, disabled at the ends of the group.
fn member_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .icon(Icon::new(icon))
        .xsmall()
        .ghost()
        .tooltip(label)
        .accessibility_label(label)
        .disabled(!enabled)
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| on_click(window, cx))
}
