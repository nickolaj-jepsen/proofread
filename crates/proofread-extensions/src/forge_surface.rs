//! The native forge surface a plugin's review request is answered in.
//!
//! A forge provider contributes review data, not a view tree: the plugin
//! constructs the host-registered [`COMPONENT`] element with its callback, and
//! the host owns what that element becomes. The callback carries only the
//! host's request (a generation and the provider identity); the plugin answers
//! with versioned plain data, which the host validates and translates into
//! common reviews. The host's own workspace displays those reviews, so the
//! application has no forge-specific view hierarchy.
//!
//! This component's status region is deliberately small: it reports which
//! forge source is selected, that reviews are being requested, or why the
//! request failed. The reviews themselves belong to the history and detail
//! regions the application already owns.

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

use crate::forge::{Answer, COMPONENT, ForgeBridge, ForgeRequest, ForgeStep, translate_answer};

/// One materialized forge surface: the provider it answers for and the load
/// session that issued its token.
#[derive(Clone)]
struct ForgePayload {
    provider: String,
    token: u64,
    compute: u64,
}

/// Adds the forge family's native component to the host's catalog.
///
/// The catalog is shared with the comparison family because the runtime mounts
/// one component module; the families keep separate names, contracts, tokens,
/// and state.
pub(crate) fn register(registry: &mut ComponentRegistry) -> Result<(), RegistryError> {
    registry.register(
        ComponentDescriptor::new(COMPONENT, Arc::new(ForgeReviewsMaterializer))
            .with_constructors(vec![ConstructorDescriptor::new(
                COMPONENT,
                vec![
                    ArgumentDescriptor::new("provider", ArgumentSchema::String),
                    ArgumentDescriptor::new("token", ArgumentSchema::Number),
                    ArgumentDescriptor::new(
                        "compute",
                        ArgumentSchema::Callback(
                            "(generation: number, provider: string, operation: string, \
                             responses: string, cx: Context) => object",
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
                        Ok(ComponentPayload::new(ForgePayload {
                            provider: provider.clone(),
                            token: *token as u64,
                            compute: *compute,
                        }))
                    }
                    _ => Err(format!(
                        "{COMPONENT} expects a provider id, the load token returned by \
                         register_forge_provider, and a review function"
                    )),
                },
            )])
            .with_documentation(
                "The host's forge source surface: pass the load token and a review \
                 function; the host requests the selected source's reviews and validates \
                 the answer.",
            ),
    )?;
    Ok(())
}

struct ForgeReviewsMaterializer;

impl ComponentMaterializer for ForgeReviewsMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let payload = request
            .payload()
            .downcast_ref::<ForgePayload>()
            .ok_or_else(|| anyhow::anyhow!("{COMPONENT} received an incompatible payload"))?
            .clone();
        let compute =
            request.resolve_data_callback(&ComponentArgument::Callback(payload.compute))?;
        let style = request.take_style();
        Ok(ForgeReviewsHost {
            payload,
            compute,
            style,
        }
        .into_any_element())
    }
}

#[derive(IntoElement)]
struct ForgeReviewsHost {
    payload: ForgePayload,
    compute: ComponentDataCallback,
    style: gpui_kit::StyleRefinement,
}

impl RenderOnce for ForgeReviewsHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let body = render_forge(&self.payload, &self.compute, window, cx);
        // A compact status line beside the rest of the plugin's view, not a
        // full-height region: the plugin's own content keeps its room.
        let mut host = div().flex_shrink_0().min_h_0().child(body);
        host.style().refine(&self.style);
        host
    }
}

/// What this materialization must do, read from one coherent forge snapshot.
fn render_forge(
    payload: &ForgePayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(bridge) = ForgeBridge::state(cx) else {
        return message(
            "proofread-forge-surface-unavailable",
            "The forge bridge is not installed.",
            true,
            cx,
        );
    };

    // Discussions and replies are answered beside the review itself, whatever
    // the review's own request is doing.
    answer_side_requests(&bridge, payload, compute, window, cx);

    let (step, title) = {
        let state = bridge.borrow();
        let title = state
            .providers()
            .iter()
            .find(|provider| provider.id() == payload.provider)
            .map(|provider| provider.title().to_owned())
            .unwrap_or_else(|| payload.provider.clone());
        (state.surface_step(&payload.provider, payload.token), title)
    };

    match step {
        ForgeStep::Stale => message(
            "proofread-forge-surface-stale",
            "This forge provider belongs to a plugin that is no longer loaded.",
            true,
            cx,
        ),
        // Nothing to say when the source is not selected or the reviews are
        // already displayed: this element is a bridge trigger, and the host's
        // own source region presents the outcome. Occupying height here would
        // take room from the plugin's content, including at the minimum
        // window, where the plugin slot is already subordinate.
        ForgeStep::Idle | ForgeStep::Ready => empty(),
        ForgeStep::Pending => message(
            "proofread-forge-surface-pending",
            &format!("Requesting reviews from {title}…"),
            false,
            cx,
        ),
        ForgeStep::Error(error) => message("proofread-forge-surface-error", &error, true, cx),
        ForgeStep::Compute(request) => {
            // The one host→plugin call for reviews. Its input is the host's
            // own request and whatever the host fetched for it so far; its
            // output is plain data the host validates before anything is
            // displayed or any request is made.
            let (operation, responses) = bridge.borrow().request_payload(&request);
            let answer = invoke_reviews(compute, &request, &operation, &responses, window, cx)
                .map_err(|error| {
                    format!(
                        "The forge provider failed: {}",
                        crate::failure::message_of(&error)
                    )
                })
                .and_then(|value| {
                    let state = bridge.borrow();
                    translate_answer(&value, &request, state.responses())
                        .map_err(|error| format!("The forge reviews were refused: {error}"))
                });
            match answer {
                Ok(Answer::Reviews(reviews)) => {
                    let stored = bridge.borrow_mut().store_result(
                        payload.token,
                        request.generation(),
                        request.provider(),
                        reviews,
                    );
                    if !stored {
                        // The request moved on; the host regions must drop
                        // the previous answer too.
                        crate::bridge::ComparisonBridge::notify_owner(cx);
                        cx.refresh_windows();
                        return message(
                            "proofread-forge-surface-stale",
                            "The forge source changed while the plugin was answering; \
                             its reviews were discarded.",
                            true,
                            cx,
                        );
                    }
                    // The reviews are drawn by the host's own workspace
                    // regions, not inside this slot. Those regions were
                    // already rendered earlier in this frame, and the
                    // plugin only answered while this slot was being
                    // materialized, so the data is newer than the frame:
                    // notify the host's observers (for entity state) and
                    // ask the window for the frame that displays the
                    // reviews. Only a stored answer does this, never a
                    // cached render.
                    crate::bridge::ComparisonBridge::notify_owner(cx);
                    cx.refresh_windows();
                    empty()
                }
                Ok(Answer::Fetch(requests)) => {
                    let job = bridge.borrow_mut().begin_fetch(
                        payload.token,
                        request.generation(),
                        request.provider(),
                        requests,
                    );
                    // The host, not the plugin, makes these requests. Starting
                    // them re-enters the host entity, so it happens after this
                    // draw; the answer re-materializes this surface.
                    if let Some(job) = job {
                        crate::bridge::ComparisonBridge::start_fetch(cx, job);
                    }
                    crate::bridge::ComparisonBridge::notify_owner(cx);
                    cx.refresh_windows();
                    empty()
                }
                Ok(
                    Answer::Threads(_)
                    | Answer::Commits(_)
                    | Answer::Waiting(_)
                    | Answer::BranchPull(_)
                    | Answer::Prepared(_)
                    | Answer::Comment(_)
                    | Answer::Revisions(_)
                    | Answer::Submitted(_),
                ) => {
                    let failure = "The forge provider answered a review request with a \
                                   threads or a prepared write."
                        .to_owned();
                    bridge.borrow_mut().fail(failure.clone());
                    crate::bridge::ComparisonBridge::notify_owner(cx);
                    cx.refresh_windows();
                    message("proofread-forge-surface-error", &failure, true, cx)
                }
                Ok(Answer::Failure(failure)) => {
                    bridge
                        .borrow_mut()
                        .fail_with(failure.kind(), failure.message().to_owned());
                    crate::bridge::ComparisonBridge::notify_owner(cx);
                    cx.refresh_windows();
                    message("proofread-forge-surface-error", failure.message(), true, cx)
                }
                Err(failure) => {
                    bridge.borrow_mut().fail(failure.clone());
                    // A failure is also host state the workspace regions
                    // display, so both paths are told, exactly as on a
                    // successful store.
                    crate::bridge::ComparisonBridge::notify_owner(cx);
                    cx.refresh_windows();
                    message("proofread-forge-surface-error", &failure, true, cx)
                }
            }
        }
    }
}

/// Answers the discussion and reply requests that are waiting for this
/// provider, each in the same one callback the review request uses.
fn answer_side_requests(
    bridge: &std::rc::Rc<std::cell::RefCell<crate::forge::ForgeState>>,
    payload: &ForgePayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) {
    let waiting = bridge
        .borrow()
        .side_requests(&payload.provider, payload.token);
    for request in waiting {
        let (operation, responses) = bridge.borrow().request_payload(&request);
        let generation = request.generation();
        let provider = request.provider().to_owned();
        let answer = invoke_reviews(compute, &request, &operation, &responses, window, cx)
            .map_err(|error| {
                format!(
                    "The forge provider failed: {}",
                    crate::failure::message_of(&error)
                )
            })
            .and_then(|value| {
                // An update's answer is a review set, whose files refer to what
                // the host fetched for that update alone.
                let responses = bridge.borrow().responses_of(generation).to_vec();
                translate_answer(&value, &request, &responses)
                    .map_err(|error| format!("The forge answer was refused: {error}"))
            });
        let mut job = None;
        let send;
        {
            let mut state = bridge.borrow_mut();
            match answer {
                Ok(Answer::Threads(set)) => {
                    state.store_threads(payload.token, generation, &provider, set);
                }
                Ok(Answer::Prepared(prepared)) => {
                    state.store_prepared(payload.token, generation, &provider, prepared);
                }
                Ok(Answer::Comment(comment)) => {
                    state.store_comment(payload.token, generation, &provider, comment);
                }
                Ok(Answer::Commits(list)) => {
                    state.store_commits(payload.token, generation, &provider, list);
                }
                Ok(Answer::Waiting(list)) => {
                    state.store_waiting(payload.token, generation, &provider, list);
                }
                Ok(Answer::BranchPull(found)) => {
                    state.store_branch_pull(payload.token, generation, &provider, found);
                }
                Ok(Answer::Revisions(latest)) => {
                    state.store_revisions(payload.token, generation, &provider, latest);
                }
                Ok(Answer::Submitted(created)) => {
                    state.store_submitted(payload.token, generation, &provider, created);
                }
                Ok(Answer::Fetch(requests)) => {
                    job = state.begin_side_fetch(payload.token, generation, &provider, requests);
                }
                Ok(Answer::Failure(failure)) => {
                    state.fail_side(generation, failure);
                }
                Ok(Answer::Reviews(reviews)) => {
                    // Only an update asks for reviews beside the one on screen;
                    // for any other request the answer is refused.
                    if !state.store_staged(payload.token, generation, &provider, reviews) {
                        state.fail_side(
                            generation,
                            crate::forge::ForgeFailure::other(
                                "The forge provider answered with reviews instead of what was asked.",
                            ),
                        );
                    }
                }
                Err(problem) => {
                    state.fail_side(generation, crate::forge::ForgeFailure::other(problem));
                }
            }
            // A confirmed review whose head was found unchanged is sent now,
            // once, by the host.
            send = state.take_pending_send();
        }
        if let Some(job) = job {
            crate::bridge::ComparisonBridge::start_fetch(cx, job);
        }
        if let Some(send) = send {
            crate::bridge::ComparisonBridge::start_send(cx, send);
        }
        crate::bridge::ComparisonBridge::notify_owner(cx);
        cx.refresh_windows();
    }
}

/// Calls the plugin's review function with the host's request.
///
/// Arguments are positional plain data: the generation the answer must echo,
/// the provider identity it must name, the operation as JSON text, and the
/// responses the host fetched so far as JSON text. The runtime's callback
/// arguments carry no objects, so structure crosses as JSON the script parses.
fn invoke_reviews(
    compute: &ComponentDataCallback,
    request: &ForgeRequest,
    operation: &str,
    responses: &str,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<gpui_shell::ComponentDataValue> {
    compute.snapshot_with(
        &[
            ComponentCallbackArgument::Number(request.generation() as f64),
            ComponentCallbackArgument::String(request.provider().to_owned()),
            ComponentCallbackArgument::String(operation.to_owned()),
            ComponentCallbackArgument::String(responses.to_owned()),
        ],
        window,
        cx,
    )
}

/// A materialized bridge element with no visible content.
fn empty() -> AnyElement {
    div().into_any_element()
}

/// A native one-message status region, observed by the production UI tests.
fn message(id: &'static str, text: &str, alert: bool, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    div()
        .id(id)
        .role(if alert { Role::Alert } else { Role::Status })
        .test_support()
        .aria_label(text.to_owned())
        .flex()
        .flex_col()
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
