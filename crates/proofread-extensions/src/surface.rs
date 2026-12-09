//! The native comparison surface a plugin's computation is drawn in.
//!
//! A plugin contributes a computation callback, not pixels: it constructs the
//! host-registered [`COMPONENT`] element with its callback, and the host owns
//! what that element becomes. This keeps three things apart that the proof
//! must not conflate — the plugin's computation, the validated plain-data
//! result, and the native view that presents it.
//!
//! The element is materialized from the plugin's own render, so the callback
//! belongs to the current render generation. The exchange happens here, during
//! materialization: the host supplies the explicit artifact request, the
//! plugin computes, the host validates the answer, and only then is it drawn.

use std::sync::Arc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, scroll::ScrollableElement as _};
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Refineable as _,
    RenderOnce, Role, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    TestSupportExt as _, Window, div,
};
use gpui_shell::{
    ArgumentDescriptor, ArgumentSchema, COMPONENT_REGISTRY_API_VERSION, ComponentArgument,
    ComponentCallbackArgument, ComponentDataCallback, ComponentDataValue, ComponentDescriptor,
    ComponentMaterializer, ComponentPayload, ComponentRegistry, ConstructorDescriptor,
    FrozenComponentRegistry, MaterializeRequest, RegistryError,
};

use crate::NATIVE_MODULE;
use crate::bridge::{
    ActiveRequest, COMPONENT, ComparisonBridge, PluginComparisonResult, validate_result,
};

/// One materialized surface: the contribution that asked for it, the load
/// session that issued its token, and the plugin's computation callback.
#[derive(Clone)]
struct SurfacePayload {
    contribution: String,
    token: u64,
    compute: u64,
}

/// Builds the host's component catalog.
///
/// The catalog is the whole native surface a plugin can reach by constructing
/// an element; it exists so the host can receive a script callback with plain
/// data, which the runtime otherwise offers no public path for.
pub(crate) fn registry() -> Result<FrozenComponentRegistry, RegistryError> {
    let mut registry = ComponentRegistry::new(COMPONENT_REGISTRY_API_VERSION, NATIVE_MODULE)?;
    registry.register(
        ComponentDescriptor::new(COMPONENT, Arc::new(ComparisonSurfaceMaterializer))
            .with_constructors(vec![ConstructorDescriptor::new(
                COMPONENT,
                vec![
                    ArgumentDescriptor::new("contribution", ArgumentSchema::String),
                    ArgumentDescriptor::new("token", ArgumentSchema::Number),
                    ArgumentDescriptor::new(
                        "compute",
                        ArgumentSchema::Callback(
                            "(generation: number, contract: number, comparison: string, \
                             originalSnapshot: string, modifiedSnapshot: string, path: string, \
                             originalMedia: string, originalSchema: string, \
                             originalEncoding: string, originalBytes: string, \
                             modifiedMedia: string, modifiedSchema: string, \
                             modifiedEncoding: string, modifiedBytes: string, \
                             cx: Context) => object",
                        ),
                    ),
                ],
                |arguments| match arguments {
                    [
                        ComponentArgument::String(contribution),
                        ComponentArgument::Number(token),
                        ComponentArgument::Callback(compute),
                    ] if !contribution.trim().is_empty()
                        && token.is_finite()
                        && token.fract() == 0.
                        && *token >= 1. =>
                    {
                        Ok(ComponentPayload::new(SurfacePayload {
                            contribution: contribution.clone(),
                            token: *token as u64,
                            compute: *compute,
                        }))
                    }
                    _ => Err(format!(
                        "{COMPONENT} expects a contribution id, the load token returned by \
                         register_comparison_tool, and a computation function"
                    )),
                },
            )])
            .with_documentation(
                "The host's comparison surface: pass the load token and a computation \
                 function; the host supplies the artifact and validates the result.",
            ),
    )?;
    // The forge family's component shares this module (the runtime mounts one
    // component module) but not its contract, token, or state.
    crate::forge_surface::register(&mut registry)?;
    crate::group_surface::register(&mut registry)?;
    crate::handoff_surface::register(&mut registry)?;
    crate::filter_surface::register(&mut registry)?;
    crate::action_surface::register(&mut registry)?;
    crate::analyzer_surface::register(&mut registry)?;
    registry.freeze()
}

struct ComparisonSurfaceMaterializer;

impl ComponentMaterializer for ComparisonSurfaceMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let payload = request
            .payload()
            .downcast_ref::<SurfacePayload>()
            .ok_or_else(|| anyhow::anyhow!("{COMPONENT} received an incompatible payload"))?
            .clone();
        let compute =
            request.resolve_data_callback(&ComponentArgument::Callback(payload.compute))?;
        let style = request.take_style();
        Ok(ComparisonSurfaceHost {
            payload,
            compute,
            style,
        }
        .into_any_element())
    }
}

#[derive(IntoElement)]
struct ComparisonSurfaceHost {
    payload: SurfacePayload,
    compute: ComponentDataCallback,
    style: StyleRefinement,
}

impl RenderOnce for ComparisonSurfaceHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let body = render_surface(&self.payload, &self.compute, window, cx);
        let mut host = div().size_full().min_h_0().child(body);
        host.style().refine(&self.style);
        host
    }
}

/// What this materialization must do, read from one coherent bridge snapshot
/// and decided before the plugin runs.
enum Step {
    Cached {
        result: PluginComparisonResult,
        title: String,
    },
    Compute {
        request: ActiveRequest,
        title: String,
    },
    Message {
        id: &'static str,
        text: String,
        alert: bool,
    },
}

/// The surface's state for this materialization, drawn as a native region.
fn render_surface(
    payload: &SurfacePayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(bridge) = ComparisonBridge::state(cx) else {
        return message(
            "proofread-plugin-comparison-unavailable",
            "The comparison bridge is not installed.",
            true,
            cx,
        );
    };

    // Every check reads one coherent snapshot, then releases the bridge before
    // the plugin runs: a host function must not observe a half-updated bridge,
    // and the plugin's computation must not borrow host state.
    let step = {
        let state = bridge.borrow();
        let title = state
            .contributions()
            .iter()
            .find(|tool| tool.id() == payload.contribution)
            .map(|tool| tool.title().to_owned());

        if state.session() != payload.token || state.plugin().is_none() || title.is_none() {
            Step::Message {
                id: "proofread-plugin-comparison-stale",
                text: "This comparison belongs to a plugin that is no longer loaded.".to_owned(),
                alert: true,
            }
        } else if state.selection().contribution() != Some(payload.contribution.as_str()) {
            Step::Message {
                id: "proofread-plugin-comparison-idle",
                text: "Select this tool in the comparison tools to compute the artifact."
                    .to_owned(),
                alert: false,
            }
        } else if let Some(error) = state.error() {
            Step::Message {
                id: "proofread-plugin-comparison-error",
                text: error.message().to_owned(),
                alert: true,
            }
        } else if let Some(request) = state.request().cloned() {
            if request.contribution() != payload.contribution {
                Step::Message {
                    id: "proofread-plugin-comparison-idle",
                    text: "Another comparison tool is selected.".to_owned(),
                    alert: false,
                }
            } else if let Some(result) = state.result()
                && result.request() == request.generation()
                && result.contribution() == request.contribution()
            {
                Step::Cached {
                    result: result.clone(),
                    title: title.unwrap_or_else(|| "Plugin comparison".to_owned()),
                }
            } else {
                Step::Compute {
                    request,
                    title: title.unwrap_or_else(|| "Plugin comparison".to_owned()),
                }
            }
        } else if state.preparing() {
            Step::Message {
                id: "proofread-plugin-comparison-pending",
                text: "Preparing the comparison…".to_owned(),
                alert: false,
            }
        } else {
            // The tool is selected but there is no artifact and nothing is being
            // prepared: this comparison supplies no file for it. Saying
            // "preparing" here would claim work that does not exist.
            Step::Message {
                id: "proofread-plugin-comparison-unavailable",
                text: "This comparison has no artifact for the selected tool.".to_owned(),
                alert: false,
            }
        }
    };

    match step {
        Step::Cached { result, title } => render_result(&result, &title, cx),
        Step::Message { id, text, alert } => message(id, &text, alert, cx),
        Step::Compute { request, title } => {
            // The one host→plugin call. Its input is the bounded explicit
            // request; its output is plain data the host validates before use.
            match invoke_compute(compute, &request, window, cx) {
                Ok(value) => match validate_result(&value, &request) {
                    Ok(result) => {
                        // Only a result that still answers the current request
                        // may update the view; a failure here means the
                        // comparison moved on during the call.
                        if bridge
                            .borrow_mut()
                            .store_result(payload.token, result.clone())
                        {
                            render_result(&result, &title, cx)
                        } else {
                            message(
                                "proofread-plugin-comparison-stale",
                                "The comparison changed while the plugin was computing; \
                                 its result was discarded.",
                                true,
                                cx,
                            )
                        }
                    }
                    Err(error) => {
                        let failure = format!("The comparison result was refused: {error}");
                        bridge.borrow_mut().fail(failure.clone());
                        message("proofread-plugin-comparison-error", &failure, true, cx)
                    }
                },
                Err(error) => {
                    let failure = format!(
                        "The comparison tool failed: {}",
                        crate::failure::message_of(&error)
                    );
                    bridge.borrow_mut().fail(failure.clone());
                    message("proofread-plugin-comparison-error", &failure, true, cx)
                }
            }
        }
    }
}

/// Calls the plugin's computation with the explicit request.
///
/// Arguments are positional because the runtime's callback boundary carries
/// plain scalars, not records: generation, comparison, both snapshot
/// identities, the path, and each side's declared media type, schema, encoding
/// and approved bytes. Bytes cross as one canonical base64 string, not one plain
/// number per byte: the runtime marshals a value node by node, so a byte array
/// would spend its whole envelope on the first few kilobytes. The host never
/// interprets the bytes.
fn invoke_compute(
    compute: &ComponentDataCallback,
    request: &ActiveRequest,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<ComponentDataValue> {
    let input = request.input();
    let side = |side: &proofread_review::ArtifactSide| {
        [
            ComponentCallbackArgument::String(side.media_type().to_owned()),
            ComponentCallbackArgument::String(side.schema().to_owned()),
            ComponentCallbackArgument::String(
                proofread_forge_protocol::wire::CONTENT_ENCODING_BASE64.to_owned(),
            ),
            ComponentCallbackArgument::String(proofread_forge_protocol::wire::encode(side.bytes())),
        ]
    };
    let original = side(input.original());
    let modified = side(input.modified());
    let arguments = [
        ComponentCallbackArgument::Number(request.generation() as f64),
        ComponentCallbackArgument::Number(f64::from(input.contract())),
        ComponentCallbackArgument::String(input.comparison().as_str().to_owned()),
        ComponentCallbackArgument::String(input.original_snapshot().as_str().to_owned()),
        ComponentCallbackArgument::String(input.modified_snapshot().as_str().to_owned()),
        ComponentCallbackArgument::String(input.path().to_owned()),
        original[0].clone(),
        original[1].clone(),
        original[2].clone(),
        original[3].clone(),
        modified[0].clone(),
        modified[1].clone(),
        modified[2].clone(),
        modified[3].clone(),
    ];
    compute.snapshot_with(&arguments, window, cx)
}

/// Draws one validated result. Everything here is host-owned: a plugin cannot
/// style, replace, or reach this view.
fn render_result(result: &PluginComparisonResult, title: &str, cx: &mut App) -> AnyElement {
    let plugin = ComparisonBridge::state(cx).map_or_else(
        || result.plugin().to_owned(),
        |state| state.borrow().plugin_name(result.plugin()),
    );
    let theme = cx.theme();
    let changed = result.rows().iter().filter(|row| row.is_changed()).count();
    let accessible = format!(
        "{title}: {} ({} changed of {} rows)",
        result.summary(),
        changed,
        result.rows().len()
    );
    let digests = format!(
        "original {} · modified {}",
        result.original_digest(),
        result.modified_digest()
    );

    let mut rows = div()
        .id("proofread-plugin-comparison-rows")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_1()
        .overflow_y_scrollbar();
    for (index, row) in result.rows().iter().enumerate() {
        let color = if row.is_changed() {
            theme.foreground
        } else {
            theme.muted_foreground
        };
        rows = rows.child(
            div()
                .id(format!(
                    "proofread-plugin-comparison-row/{}/{}",
                    result.request(),
                    index
                ))
                .test_support()
                .aria_label(row.text().to_owned())
                .text_xs()
                .text_color(color)
                .child(row.text().to_owned()),
        );
    }

    div()
        .id("proofread-plugin-comparison")
        .role(Role::Region)
        .test_support()
        .aria_label(accessible)
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .gap_1()
        .p_2()
        .text_color(theme.foreground)
        .child(
            div()
                .id("proofread-plugin-comparison-tool")
                .test_support()
                .aria_label(title.to_owned())
                .text_xs()
                .font_medium()
                .text_color(theme.muted_foreground)
                .child(format!("{title} · computed by the plugin")),
        )
        .child(
            div()
                .id("proofread-plugin-comparison-provider")
                .test_support()
                .aria_label(format!("Provided by the plugin {plugin}"))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("Provided by the plugin {plugin}")),
        )
        .child(
            div()
                .id("proofread-plugin-comparison-summary")
                .role(Role::Status)
                .test_support()
                .aria_label(result.summary().to_owned())
                .text_sm()
                .child(result.summary().to_owned()),
        )
        .child(
            div()
                .id("proofread-plugin-comparison-digests")
                .test_support()
                .aria_label(digests.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(digests),
        )
        .child(rows)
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
        .size_full()
        .min_h_0()
        .p_2()
        .text_xs()
        .text_color(if alert {
            theme.danger
        } else {
            theme.muted_foreground
        })
        .child(text.to_owned())
        .into_any_element()
}
