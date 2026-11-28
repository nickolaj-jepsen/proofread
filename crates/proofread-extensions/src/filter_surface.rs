//! The native file-filter surface a plugin's filtering function is answered in.
//!
//! A file filter contributes a computation, not pixels: it constructs the
//! host-registered [`FILTER_COMPONENT`] element with its function, and the host
//! owns what that element becomes. When the workspace asks a filter about the
//! comparison on screen the host stores the request; the next time this element
//! materializes it calls the function with the request, validates the answer
//! against the contract (see the `filter` module) and stores only an answer to
//! the current request. The element draws one status line; the list and the
//! control that chooses a filter are the application's own.

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Refineable as _,
    RenderOnce, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    div,
};
use gpui_shell::{
    ArgumentDescriptor, ArgumentSchema, ComponentArgument, ComponentCallbackArgument,
    ComponentDataCallback, ComponentDataValue, ComponentDescriptor, ComponentMaterializer,
    ComponentPayload, ComponentRegistry, ConstructorDescriptor, MaterializeRequest, RegistryError,
};

use crate::filter::{
    FILTER_COMPONENT, FILTER_CONTRACT_VERSION, FILTER_HOST_FUNCTION, FileFilter, FilterAsk,
    Refusal, validate_answer,
};

/// One materialized file filter surface: the filter that asked for it, the load
/// token that issued its access, and the plugin's filtering function.
#[derive(Clone)]
struct FilterPayload {
    filter: String,
    token: u64,
    compute: u64,
}

/// Registers the host's file-filter component in the one catalog a plugin can
/// construct host elements from.
pub(crate) fn register(registry: &mut ComponentRegistry) -> Result<(), RegistryError> {
    registry
        .register(
            ComponentDescriptor::new(FILTER_COMPONENT, Arc::new(FilterMaterializer))
                .with_constructors(vec![ConstructorDescriptor::new(
                    FILTER_COMPONENT,
                    vec![
                        ArgumentDescriptor::new("filter", ArgumentSchema::String),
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
                            ComponentArgument::String(filter),
                            ComponentArgument::Number(token),
                            ComponentArgument::Callback(compute),
                        ] if !filter.trim().is_empty()
                            && token.is_finite()
                            && token.fract() == 0.
                            && *token >= 1. =>
                        {
                            Ok(ComponentPayload::new(FilterPayload {
                                filter: filter.clone(),
                                token: *token as u64,
                                compute: *compute,
                            }))
                        }
                        _ => Err(format!(
                            "{FILTER_COMPONENT} expects a filter id, the load token returned by \
                             {FILTER_HOST_FUNCTION}, and a filtering function"
                        )),
                    },
                )])
                .with_documentation(
                    "The host's file-filter surface: pass the filter id, the load token and a \
                     filtering function; the host supplies the comparison's files and \
                     validates which it keeps.",
                ),
        )
        .map(|_| ())
}

struct FilterMaterializer;

impl ComponentMaterializer for FilterMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let payload = request
            .payload()
            .downcast_ref::<FilterPayload>()
            .ok_or_else(|| anyhow::anyhow!("{FILTER_COMPONENT} received an incompatible payload"))?
            .clone();
        let compute =
            request.resolve_data_callback(&ComponentArgument::Callback(payload.compute))?;
        let style = request.take_style();
        Ok(FilterHost {
            payload,
            compute,
            style,
        }
        .into_any_element())
    }
}

#[derive(IntoElement)]
struct FilterHost {
    payload: FilterPayload,
    compute: ComponentDataCallback,
    style: gpui_kit::StyleRefinement,
}

impl RenderOnce for FilterHost {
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
        ask: Box<FilterAsk>,
        filter: FileFilter,
    },
    Message {
        id: &'static str,
        text: String,
        alert: bool,
    },
}

/// What the plugin's function said for the current request.
enum Outcome<T> {
    /// Not ready: ask again when this view next renders.
    Working,
    /// A valid answer, to store.
    Answered(T),
    /// The function failed or its answer was refused; the reason is shown.
    Failed(String),
    /// The answer was for an older request than the current one, and is dropped.
    Stale,
}

fn render_surface(
    payload: &FilterPayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(bridge) = crate::bridge::ComparisonBridge::state(cx) else {
        return message(
            "proofread-plugin-filter-unavailable",
            "The file-filter bridge is not installed.",
            true,
            cx,
        );
    };

    // One coherent snapshot, released before the plugin runs.
    let step = {
        let state = bridge.borrow();
        match state.filters().for_surface(&payload.filter, payload.token) {
            Some(filter) => match state.filters().current() {
                Some(ask) if ask.key() != filter.key() => Step::Message {
                    id: "proofread-plugin-filter-other",
                    text: "Another file filter answers the current request.".to_owned(),
                    alert: false,
                },
                Some(ask) if !state.filters().is_settled() => Step::Compute {
                    ask: Box::new(ask.clone()),
                    filter: filter.clone(),
                },
                Some(_) => Step::Message {
                    id: "proofread-plugin-filter-settled",
                    text: format!("The {} filter answered.", filter.title()),
                    alert: false,
                },
                None => Step::Message {
                    id: "proofread-plugin-filter-idle",
                    text: format!("The {} filter is ready.", filter.title()),
                    alert: false,
                },
            },
            None => Step::Message {
                id: "proofread-plugin-filter-stale",
                text: "This file filter belongs to a plugin that is no longer loaded.".to_owned(),
                alert: true,
            },
        }
    };

    match step {
        Step::Message { id, text, alert } => message(id, &text, alert, cx),
        Step::Compute { ask, filter } => {
            let generation = ask.generation();
            let arguments = [
                ComponentCallbackArgument::Number(generation as f64),
                ComponentCallbackArgument::Number(f64::from(FILTER_CONTRACT_VERSION)),
                ComponentCallbackArgument::String(ask.json()),
            ];
            let outcome = match compute.snapshot_with(&arguments, window, cx) {
                // Not ready: ask again when this view next renders.
                Ok(ComponentDataValue::Null) => Outcome::Working,
                Ok(value) => match validate_answer(&value, &ask) {
                    Ok(keep) => Outcome::Answered(keep),
                    Err(Refusal::Stale) => Outcome::Stale,
                    Err(Refusal::Refused(why)) => Outcome::Failed(format!(
                        "The {} filter's answer was refused: {why}",
                        filter.title()
                    )),
                },
                Err(error) => Outcome::Failed(format!(
                    "The {} filter failed: {}",
                    filter.title(),
                    crate::failure::message_of(&error)
                )),
            };
            let (text, changed) = match outcome {
                Outcome::Working => (format!("The {} filter is working.", filter.title()), false),
                Outcome::Answered(keep) => {
                    bridge
                        .borrow_mut()
                        .filters_mut()
                        .store(payload.token, generation, keep);
                    (format!("The {} filter answered.", filter.title()), true)
                }
                Outcome::Failed(failure) => {
                    bridge.borrow_mut().filters_mut().fail(
                        payload.token,
                        generation,
                        failure.clone(),
                    );
                    (failure, true)
                }
                Outcome::Stale => {
                    bridge.borrow_mut().filters_mut().note_dropped();
                    (
                        "A filter answer for an older request was dropped.".to_owned(),
                        false,
                    )
                }
            };
            if changed {
                // The list belongs to the application root, which renders before
                // this surface materializes: tell its observers and ask for the
                // frame that shows the answer. A filter still working asks for
                // nothing, so it cannot loop.
                crate::bridge::ComparisonBridge::notify_owner(cx);
                cx.refresh_windows();
            }
            message("proofread-plugin-filter-answered", &text, false, cx)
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
