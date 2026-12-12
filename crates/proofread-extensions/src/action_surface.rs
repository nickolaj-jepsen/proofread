//! The native finding-action surface a plugin's action function is answered in.
//!
//! A finding action contributes a computation, not pixels: it constructs the
//! host-registered [`ACTION_COMPONENT`] element with its function, and the host
//! owns what that element becomes. When the reviewer invokes an action on a
//! finding the host stores the request; the next time this element materializes
//! it calls the function with the request, validates the answer against the
//! contract (see the `action` module) and stores only an answer to the current
//! request. The element draws one status line; the card, the controls and the
//! editor or clipboard the effect reaches are the application's own.

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Refineable as _,
    RenderOnce, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    div,
};
use gpui_shell::{
    ArgumentDescriptor, ArgumentSchema, ComponentArgument, ComponentDataCallback,
    ComponentDescriptor, ComponentMaterializer, ComponentPayload, ComponentRegistry,
    ConstructorDescriptor, MaterializeRequest, RegistryError,
};

use crate::action::{
    ACTION_COMPONENT, ACTION_CONTRACT_VERSION, ACTION_HOST_FUNCTION, ActionAsk, FindingAction,
    Refusal, validate_answer,
};
use crate::request::{Answer, Authorized, Rejected, Verdict};

/// One materialized finding action surface: the action that asked for it, the load
/// token that issued its access, and the plugin's action function.
#[derive(Clone)]
struct ActionPayload {
    action: String,
    token: u64,
    compute: u64,
}

/// Registers the host's finding-action component in the one catalog a plugin can
/// construct host elements from.
pub(crate) fn register(registry: &mut ComponentRegistry) -> Result<(), RegistryError> {
    registry
        .register(
            ComponentDescriptor::new(ACTION_COMPONENT, Arc::new(ActionMaterializer))
                .with_constructors(vec![ConstructorDescriptor::new(
                    ACTION_COMPONENT,
                    vec![
                        ArgumentDescriptor::new("action", ArgumentSchema::String),
                        ArgumentDescriptor::new("token", ArgumentSchema::Number),
                        ArgumentDescriptor::new(
                            "compute",
                            ArgumentSchema::Callback(
                                "(request: number, contract: number, document: string) => object",
                            ),
                        ),
                    ],
                    |arguments| match arguments {
                        [
                            ComponentArgument::String(action),
                            ComponentArgument::Number(token),
                            ComponentArgument::Callback(compute),
                        ] if !action.trim().is_empty()
                            && token.is_finite()
                            && token.fract() == 0.
                            && *token >= 1. =>
                        {
                            Ok(ComponentPayload::new(ActionPayload {
                                action: action.clone(),
                                token: *token as u64,
                                compute: *compute,
                            }))
                        }
                        _ => Err(format!(
                            "{ACTION_COMPONENT} expects an action id, the load token returned by \
                             {ACTION_HOST_FUNCTION}, and an action function"
                        )),
                    },
                )])
                .with_documentation(
                    "The host's finding-action surface: pass the action id, the load token and \
                     an action function; the host supplies the one finding and validates the \
                     effect it answers with.",
                ),
        )
        .map(|_| ())
}

struct ActionMaterializer;

impl ComponentMaterializer for ActionMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let payload = request
            .payload()
            .downcast_ref::<ActionPayload>()
            .ok_or_else(|| anyhow::anyhow!("{ACTION_COMPONENT} received an incompatible payload"))?
            .clone();
        let compute =
            request.resolve_data_callback(&ComponentArgument::Callback(payload.compute))?;
        let style = request.take_style();
        Ok(ActionHost {
            payload,
            compute,
            style,
        }
        .into_any_element())
    }
}

#[derive(IntoElement)]
struct ActionHost {
    payload: ActionPayload,
    compute: ComponentDataCallback,
    style: gpui_kit::StyleRefinement,
}

impl RenderOnce for ActionHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let body = render_surface(&self.payload, &self.compute, window, cx);
        let mut host = div().w_full().min_h_0().flex_shrink_0().child(body);
        host.style().refine(&self.style);
        host
    }
}

/// What this materialization must do, decided from one coherent bridge
/// snapshot before the plugin runs.
enum Step {
    Compute {
        ask: Box<Authorized<ActionAsk>>,
        action: FindingAction,
    },
    Message {
        id: &'static str,
        text: String,
        alert: bool,
    },
}

fn render_surface(
    payload: &ActionPayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(bridge) = crate::bridge::ComparisonBridge::state(cx) else {
        return message(
            "proofread-plugin-action-unavailable",
            "The finding-action bridge is not installed.",
            true,
            cx,
        );
    };

    // One coherent snapshot, released before the plugin runs.
    let step = {
        let state = bridge.borrow();
        match state.actions().for_surface(&payload.action, payload.token) {
            Some(action) => match state.actions().current() {
                Some(ask) if ask.key() != action.key() => Step::Message {
                    id: "proofread-plugin-action-other",
                    text: "Another finding action answers the current request.".to_owned(),
                    alert: false,
                },
                Some(ask) if !state.actions().is_settled() => Step::Compute {
                    ask: Box::new(Authorized::new(payload.token, ask.clone())),
                    action: action.clone(),
                },
                Some(_) => Step::Message {
                    id: "proofread-plugin-action-settled",
                    text: format!("The {} action answered.", action.title()),
                    alert: false,
                },
                None => Step::Message {
                    id: "proofread-plugin-action-idle",
                    text: format!("The {} action is ready.", action.title()),
                    alert: false,
                },
            },
            None => Step::Message {
                id: "proofread-plugin-action-stale",
                text: "This finding action belongs to a plugin that is no longer loaded."
                    .to_owned(),
                alert: true,
            },
        }
    };

    match step {
        Step::Message { id, text, alert } => message(id, &text, alert, cx),
        Step::Compute { ask, action } => {
            // The snapshot above released the bridge; the plugin now runs with
            // only this request, and what it does meanwhile is seen again when
            // the answer is settled.
            let title = action.title();
            let (text, verdict) = match ask.invoke(
                compute,
                window,
                cx,
                ACTION_CONTRACT_VERSION,
                |value, ask| {
                    validate_answer(value, ask).map_err(|refusal| match refusal {
                        Refusal::Stale => Rejected::Stale,
                        Refusal::Refused(why) => Rejected::Refused(format!(
                            "The {title} action's answer was refused: {why}"
                        )),
                    })
                },
            ) {
                Answer::Working => (format!("The {title} action is working."), Verdict::Working),
                Answer::Answered(effect) => (
                    format!("The {title} action answered."),
                    Verdict::Keep(effect),
                ),
                Answer::Failed(error) => {
                    let text = format!("The {title} action failed: {error}");
                    (text.clone(), Verdict::Reject(text))
                }
                Answer::Refused(why) => (why.clone(), Verdict::Reject(why)),
                Answer::Stale => (
                    "An action answer for an older request was dropped.".to_owned(),
                    Verdict::Drop,
                ),
            };
            let wake = {
                let mut state = bridge.borrow_mut();
                ask.settle(state.actions_mut(), verdict)
            };
            // The borrow is released before the owner is told, and only a
            // settlement that changed the action tells it.
            wake.wake_owner(cx);
            message("proofread-plugin-action-answered", &text, false, cx)
        }
    }
}

/// A native one-message region, observed by the production UI tests.
fn message(id: &'static str, text: &str, alert: bool, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    div()
        .id(id)
        .role(if alert { Role::Alert } else { Role::Status })
        .test_support()
        .aria_label(text.to_owned())
        .flex()
        .flex_col()
        .w_full()
        .min_h_0()
        .flex_shrink_0()
        .px_2()
        .py_1()
        .text_xs()
        .text_color(if alert {
            theme.danger
        } else {
            theme.muted_foreground
        })
        .child(div().min_w_0().truncate().child(text.to_owned()))
        .into_any_element()
}
