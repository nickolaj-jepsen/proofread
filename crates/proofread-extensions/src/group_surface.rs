//! The native grouping surface a plugin's group computation is drawn in.
//!
//! A grouping provider contributes a computation, not pixels: it constructs the
//! host-registered [`GROUPING_COMPONENT`] element with its callback, and the
//! host owns what that element becomes. The exchange happens during
//! materialization: the host supplies the bounded description of the review,
//! the plugin derives its ordered groups, the host validates them against that
//! same description, and only then are they stored for the review outline.
//!
//! This surface draws only a status line. The groups themselves are presented
//! and navigated by the host's own review outline, so grouping data stays
//! separate from comparison presentation and a plugin cannot replace host
//! navigation with its own.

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

use crate::group::{
    CONTRACT, GROUPING_COMPONENT, GROUPING_HOST_FUNCTION, GroupRequest, validate_groups,
};

/// One materialized grouping surface: the provider that asked for it, the load
/// token that issued its access, and the plugin's computation callback.
#[derive(Clone)]
struct GroupSurfacePayload {
    provider: String,
    token: u64,
    compute: u64,
}

/// Registers the host's grouping component in the one catalog a plugin can
/// construct host elements from.
pub(crate) fn register(registry: &mut ComponentRegistry) -> Result<(), RegistryError> {
    registry
        .register(
        ComponentDescriptor::new(GROUPING_COMPONENT, Arc::new(GroupSurfaceMaterializer))
            .with_constructors(vec![ConstructorDescriptor::new(
                GROUPING_COMPONENT,
                vec![
                    ArgumentDescriptor::new("provider", ArgumentSchema::String),
                    ArgumentDescriptor::new("token", ArgumentSchema::Number),
                    ArgumentDescriptor::new(
                        "compute",
                        ArgumentSchema::Callback(
                            "(request: number, contract: number, source: string, \
                             comparisons: Array<[id: string, original: string, \
                             modified: string, files: Array<[id: string, path: string, \
                             status: string]>]>) => object",
                        ),
                    ),
                ],
                |arguments| match arguments {
                    [
                        ComponentArgument::String(provider),
                        ComponentArgument::Number(token),
                        ComponentArgument::Callback(compute),
                    ] if !provider.trim().is_empty()
                        && token.is_finite()
                        && token.fract() == 0.
                        && *token >= 1. =>
                    {
                        Ok(ComponentPayload::new(GroupSurfacePayload {
                            provider: provider.clone(),
                            token: *token as u64,
                            compute: *compute,
                        }))
                    }
                    _ => Err(format!(
                        "{GROUPING_COMPONENT} expects a provider id, the load token returned by \
                         {GROUPING_HOST_FUNCTION}, and a grouping function"
                    )),
                },
            )])
            .with_documentation(
                "The host's grouping surface: pass the load token and a group computation; \
                 the host supplies the review description and validates the groups.",
            ))
        .map(|_| ())
}

struct GroupSurfaceMaterializer;

impl ComponentMaterializer for GroupSurfaceMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let payload = request
            .payload()
            .downcast_ref::<GroupSurfacePayload>()
            .ok_or_else(|| {
                anyhow::anyhow!("{GROUPING_COMPONENT} received an incompatible payload")
            })?
            .clone();
        let compute =
            request.resolve_data_callback(&ComponentArgument::Callback(payload.compute))?;
        let style = request.take_style();
        Ok(GroupSurfaceHost {
            payload,
            compute,
            style,
        }
        .into_any_element())
    }
}

#[derive(IntoElement)]
struct GroupSurfaceHost {
    payload: GroupSurfacePayload,
    compute: ComponentDataCallback,
    style: gpui_kit::StyleRefinement,
}

impl RenderOnce for GroupSurfaceHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let body = render_surface(&self.payload, &self.compute, window, cx);
        // The grouping surface reports status; it never takes the plugin's
        // height from the elements beside it.
        let mut host = div().w_full().min_h_0().flex_shrink_0().child(body);
        host.style().refine(&self.style);
        host
    }
}

/// What this materialization must do, decided from one coherent bridge
/// snapshot before the plugin runs.
enum Step {
    Cached {
        title: String,
        groups: proofread_review::ReviewGroups,
        source: String,
        comparisons: usize,
    },
    Compute {
        title: String,
        request: GroupRequest,
    },
    Message {
        id: &'static str,
        text: String,
        alert: bool,
    },
}

fn render_surface(
    payload: &GroupSurfacePayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(bridge) = crate::bridge::ComparisonBridge::state(cx) else {
        return message(
            "proofread-plugin-groups-unavailable",
            "The grouping bridge is not installed.",
            true,
            cx,
        );
    };

    // One coherent snapshot, released before the plugin runs: a host function
    // must not observe a half-updated bridge, and the plugin's computation must
    // not borrow host state.
    let step = {
        let state = bridge.borrow();
        let provider = state
            .group_provider()
            .map(|provider| provider.id().to_owned());
        let title = state
            .group_provider()
            .map(|provider| provider.title().to_owned())
            .unwrap_or_else(|| "Review groups".to_owned());
        if state.group_session() != payload.token
            || state.group_plugin().is_none()
            || provider.as_deref() != Some(payload.provider.as_str())
        {
            Step::Message {
                id: "proofread-plugin-groups-stale",
                text: "These review groups belong to a plugin that is no longer loaded.".to_owned(),
                alert: true,
            }
        } else if let Some(error) = state.grouping_state().message() {
            Step::Message {
                id: "proofread-plugin-groups-error",
                text: error.to_owned(),
                alert: true,
            }
        } else if let Some(request) = state.group_request() {
            if request.provider() != payload.provider {
                Step::Message {
                    id: "proofread-plugin-groups-stale",
                    text: "Another grouping provider answers this review.".to_owned(),
                    alert: false,
                }
            } else if let Some(groups) = state.groups_for(request) {
                Step::Cached {
                    title,
                    groups: groups.clone(),
                    source: request.context().source().to_owned(),
                    comparisons: request.context().comparisons().len(),
                }
            } else {
                Step::Compute {
                    title,
                    request: request.clone(),
                }
            }
        } else {
            Step::Message {
                id: "proofread-plugin-groups-pending",
                text: "No review to organize yet.".to_owned(),
                alert: false,
            }
        }
    };

    match step {
        Step::Cached {
            title,
            groups,
            source,
            comparisons,
        } => status(&title, &groups, &source, comparisons, cx),
        Step::Message { id, text, alert } => message(id, &text, alert, cx),
        Step::Compute { title, request } => {
            // The one host→plugin call for grouping. Its input is the bounded
            // review description; its output is plain data the host validates
            // before use.
            match invoke_compute(compute, &request, window, cx) {
                Ok(value) => match validate_groups(&value, &request) {
                    Ok(groups) => {
                        let stored = bridge.borrow_mut().store_groups(
                            payload.token,
                            request.generation(),
                            groups.clone(),
                        );
                        if stored {
                            // The review outline belongs to the application
                            // root, which renders before this surface
                            // materializes: the groups are newer than the frame
                            // being drawn. Notify the host's observers for
                            // entity state and ask for the frame that displays
                            // the validated groups. Only a stored answer does
                            // this; a cached render never does.
                            crate::bridge::ComparisonBridge::notify_owner(cx);
                            cx.refresh_windows();
                            status(
                                &title,
                                &groups,
                                request.context().source(),
                                request.context().comparisons().len(),
                                cx,
                            )
                        } else {
                            crate::bridge::ComparisonBridge::notify_owner(cx);
                            cx.refresh_windows();
                            message(
                                "proofread-plugin-groups-stale",
                                "The review changed while the plugin was grouping it; \
                                 its groups were discarded.",
                                true,
                                cx,
                            )
                        }
                    }
                    Err(error) => {
                        let failure = format!("The review groups were refused: {error}");
                        bridge.borrow_mut().fail_groups(failure.clone());
                        crate::bridge::ComparisonBridge::notify_owner(cx);
                        cx.refresh_windows();
                        message("proofread-plugin-groups-error", &failure, true, cx)
                    }
                },
                Err(error) => {
                    let failure = format!(
                        "The grouping provider failed: {}",
                        crate::failure::message_of(&error)
                    );
                    bridge.borrow_mut().fail_groups(failure.clone());
                    crate::bridge::ComparisonBridge::notify_owner(cx);
                    cx.refresh_windows();
                    message("proofread-plugin-groups-error", &failure, true, cx)
                }
            }
        }
    }
}

/// Calls the plugin's grouping function with the bounded review description.
///
/// Arguments are positional because the runtime's callback boundary carries
/// plain scalars and arrays, not records: the review generation, the contract
/// version, the source identity, and then each comparison's identity, snapshot
/// pair, and changed files.
fn invoke_compute(
    compute: &ComponentDataCallback,
    request: &GroupRequest,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<ComponentDataValue> {
    let context = request.context();
    let comparisons = context
        .comparisons()
        .iter()
        .map(|comparison| {
            let files = comparison
                .files()
                .iter()
                .map(|file| {
                    ComponentCallbackArgument::Array(vec![
                        ComponentCallbackArgument::String(file.id().to_owned()),
                        ComponentCallbackArgument::String(file.path().to_owned()),
                        ComponentCallbackArgument::String(file.status().to_owned()),
                    ])
                })
                .collect();
            ComponentCallbackArgument::Array(vec![
                ComponentCallbackArgument::String(comparison.id().to_owned()),
                ComponentCallbackArgument::String(comparison.original().to_owned()),
                ComponentCallbackArgument::String(comparison.modified().to_owned()),
                ComponentCallbackArgument::Array(files),
            ])
        })
        .collect();
    let arguments = [
        ComponentCallbackArgument::Number(request.generation() as f64),
        ComponentCallbackArgument::Number(f64::from(CONTRACT)),
        ComponentCallbackArgument::String(context.source().to_owned()),
        ComponentCallbackArgument::Array(comparisons),
    ];
    compute.snapshot_with(&arguments, window, cx)
}

/// The host-owned status line for the validated groups. It states what the
/// plugin contributed; navigation stays in the host's outline.
fn status(
    title: &str,
    groups: &proofread_review::ReviewGroups,
    source: &str,
    comparisons: usize,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let text = format!(
        "{title} · {} groups over {source} ({comparisons} comparisons)",
        groups.len()
    );
    div()
        .id("proofread-plugin-groups")
        .role(Role::Status)
        .test_support()
        .aria_label(text.clone())
        .flex()
        .flex_col()
        .w_full()
        .min_h_0()
        .flex_shrink_0()
        .px_2()
        .py_1()
        .text_xs()
        .text_color(theme.muted_foreground)
        // One line, so the plugin's own height never squeezes the comparison
        // beside it; the full text stays available as the accessible label.
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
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
