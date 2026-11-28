//! The native handoff surface a plugin's formatting function is answered in.
//!
//! A handoff format contributes a computation, not pixels: it constructs the
//! host-registered [`HANDOFF_COMPONENT`] element with its function, and the host
//! owns what that element becomes. When the reviewer asks for a document the
//! host stores the request; the next time this element materializes it calls the
//! function with the request, validates the answer against the contract (see
//! the `handoff` module) and stores only a document that answers the current
//! request. The element draws one status line; the document is previewed,
//! copied and saved by the application itself.

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Refineable as _,
    RenderOnce, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    div,
};
use gpui_shell::{
    ArgumentDescriptor, ArgumentSchema, ComponentArgument, ComponentCallbackArgument,
    ComponentDataCallback, ComponentDescriptor, ComponentMaterializer, ComponentPayload,
    ComponentRegistry, ConstructorDescriptor, MaterializeRequest, RegistryError,
};

use crate::handoff::{
    CONTRACT, HANDOFF_COMPONENT, HANDOFF_HOST_FUNCTION, HandoffAsk, HandoffFormat, Refusal,
    validate_document,
};

/// One materialized handoff surface: the format that asked for it, the load
/// token that issued its access, and the plugin's formatting function.
#[derive(Clone)]
struct HandoffPayload {
    format: String,
    token: u64,
    compute: u64,
}

/// Registers the host's handoff component in the one catalog a plugin can
/// construct host elements from.
pub(crate) fn register(registry: &mut ComponentRegistry) -> Result<(), RegistryError> {
    registry
        .register(
            ComponentDescriptor::new(HANDOFF_COMPONENT, Arc::new(HandoffMaterializer))
                .with_constructors(vec![ConstructorDescriptor::new(
                    HANDOFF_COMPONENT,
                    vec![
                        ArgumentDescriptor::new("format", ArgumentSchema::String),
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
                            ComponentArgument::String(format),
                            ComponentArgument::Number(token),
                            ComponentArgument::Callback(compute),
                        ] if !format.trim().is_empty()
                            && token.is_finite()
                            && token.fract() == 0.
                            && *token >= 1. =>
                        {
                            Ok(ComponentPayload::new(HandoffPayload {
                                format: format.clone(),
                                token: *token as u64,
                                compute: *compute,
                            }))
                        }
                        _ => Err(format!(
                            "{HANDOFF_COMPONENT} expects a format id, the load token returned by \
                             {HANDOFF_HOST_FUNCTION}, and a formatting function"
                        )),
                    },
                )])
                .with_documentation(
                    "The host's handoff surface: pass the load token and a formatting function; \
                     the host supplies the selected findings and validates the document.",
                ),
        )
        .map(|_| ())
}

struct HandoffMaterializer;

impl ComponentMaterializer for HandoffMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let payload = request
            .payload()
            .downcast_ref::<HandoffPayload>()
            .ok_or_else(|| anyhow::anyhow!("{HANDOFF_COMPONENT} received an incompatible payload"))?
            .clone();
        let compute =
            request.resolve_data_callback(&ComponentArgument::Callback(payload.compute))?;
        let style = request.take_style();
        Ok(HandoffHost {
            payload,
            compute,
            style,
        }
        .into_any_element())
    }
}

#[derive(IntoElement)]
struct HandoffHost {
    payload: HandoffPayload,
    compute: ComponentDataCallback,
    style: gpui_kit::StyleRefinement,
}

impl RenderOnce for HandoffHost {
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
        ask: Box<HandoffAsk>,
        format: HandoffFormat,
    },
    Message {
        id: &'static str,
        text: String,
        alert: bool,
    },
}

fn render_surface(
    payload: &HandoffPayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(bridge) = crate::bridge::ComparisonBridge::state(cx) else {
        return message(
            "proofread-plugin-handoff-unavailable",
            "The handoff bridge is not installed.",
            true,
            cx,
        );
    };

    // One coherent snapshot, released before the plugin runs.
    let step = {
        let state = bridge.borrow();
        let format = state.handoff_format(&payload.format).cloned();
        match format {
            Some(format) if state.handoff_session(&payload.format) == payload.token => {
                match state.handoff_ask() {
                    Some(ask) if ask.format() != payload.format => Step::Message {
                        id: "proofread-plugin-handoff-other",
                        text: "Another handoff format answers the current request.".to_owned(),
                        alert: false,
                    },
                    Some(ask) if !state.handoff_settled() => Step::Compute {
                        ask: Box::new(ask.clone()),
                        format,
                    },
                    Some(_) => Step::Message {
                        id: "proofread-plugin-handoff-settled",
                        text: format!("The {} handoff was prepared.", format.title()),
                        alert: false,
                    },
                    None => Step::Message {
                        id: "proofread-plugin-handoff-idle",
                        text: format!("The {} handoff format is ready.", format.title()),
                        alert: false,
                    },
                }
            }
            _ => Step::Message {
                id: "proofread-plugin-handoff-stale",
                text: "This handoff format belongs to a plugin that is no longer loaded."
                    .to_owned(),
                alert: true,
            },
        }
    };

    match step {
        Step::Message { id, text, alert } => message(id, &text, alert, cx),
        Step::Compute { ask, format } => {
            let generation = ask.generation();
            let arguments = [
                ComponentCallbackArgument::Number(generation as f64),
                ComponentCallbackArgument::Number(f64::from(CONTRACT)),
                ComponentCallbackArgument::String(ask.json()),
            ];
            let outcome = match compute.snapshot_with(&arguments, window, cx) {
                Ok(value) => match validate_document(&value, &ask, &format) {
                    Ok(document) => Ok(document),
                    // A late answer for an older request is dropped silently.
                    Err(Refusal::Stale) => Err(None),
                    Err(Refusal::Refused(why)) => Err(Some(format!(
                        "The {} handoff format's document was refused: {why}",
                        format.title()
                    ))),
                },
                Err(error) => Err(Some(format!(
                    "The {} handoff format failed: {}",
                    format.title(),
                    crate::failure::message_of(&error)
                ))),
            };
            let (text, changed) = match outcome {
                Ok(document) => {
                    bridge
                        .borrow_mut()
                        .store_handoff(payload.token, generation, document);
                    (
                        format!("The {} handoff was prepared.", format.title()),
                        true,
                    )
                }
                Err(Some(failure)) => {
                    bridge
                        .borrow_mut()
                        .fail_handoff(payload.token, generation, failure.clone());
                    (failure, true)
                }
                Err(None) => (
                    "A handoff answer for an older request was dropped.".to_owned(),
                    false,
                ),
            };
            if changed {
                // The dialog belongs to the application root, which renders
                // before this surface materializes: tell the host's observers
                // and ask for the frame that shows the document. A dropped
                // stale answer asks for nothing, so it cannot loop.
                crate::bridge::ComparisonBridge::notify_owner(cx);
                cx.refresh_windows();
            }
            message("proofread-plugin-handoff-answered", &text, false, cx)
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
