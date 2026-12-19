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

#[derive(Clone)]
pub(crate) struct ForgePayload {
    pub(crate) provider: String,
    pub(crate) token: u64,
    compute: u64,
}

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
        let mut host = div().flex_shrink_0().min_h_0().child(body);
        host.style().refine(&self.style);
        host
    }
}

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

    crate::unseen::keep_forge(payload, compute, window, cx);
    let waiting = bridge
        .borrow()
        .side_requests(&payload.provider, payload.token);
    answer_requests(&bridge, payload, compute, waiting, window, cx);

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
        ForgeStep::Idle | ForgeStep::Ready => empty(),
        ForgeStep::Pending => message(
            "proofread-forge-surface-pending",
            &format!("Requesting reviews from {title}…"),
            false,
            cx,
        ),
        ForgeStep::Error(error) => message("proofread-forge-surface-error", &error, true, cx),
        ForgeStep::Compute(request) => {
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
                    // Only a stored answer does this, never a cached render.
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
                    | Answer::Submitted(_)
                    | Answer::Acted(_)
                    | Answer::Account(_),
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
                    crate::bridge::ComparisonBridge::notify_owner(cx);
                    cx.refresh_windows();
                    message("proofread-forge-surface-error", &failure, true, cx)
                }
            }
        }
    }
}

/// Tells how many it answered.
pub(crate) fn answer_requests(
    bridge: &std::rc::Rc<std::cell::RefCell<crate::forge::ForgeState>>,
    payload: &ForgePayload,
    compute: &ComponentDataCallback,
    requests: Vec<ForgeRequest>,
    window: &mut Window,
    cx: &mut App,
) -> usize {
    let mut answered = 0;
    for request in requests {
        let (operation, responses) = bridge.borrow().request_payload(&request);
        let generation = request.generation();
        let provider = request.provider().to_owned();
        let answer = invoke_reviews(compute, &request, &operation, &responses, window, cx);
        if answer.as_ref().is_err_and(crate::unseen::is_outdated) {
            continue;
        }
        answered += 1;
        let answer = answer
            .map_err(|error| {
                format!(
                    "The forge provider failed: {}",
                    crate::failure::message_of(&error)
                )
            })
            .and_then(|value| {
                let responses = bridge.borrow().responses_of(generation).to_vec();
                translate_answer(&value, &request, &responses)
                    .map_err(|error| format!("The forge answer was refused: {error}"))
            });
        let mut job = None;
        let send;
        let act;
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
                Ok(Answer::Acted(acted)) => {
                    state.store_acted(payload.token, generation, &provider, acted);
                }
                Ok(Answer::Account(account)) => {
                    state.store_account(payload.token, generation, &provider, &account);
                }
                Ok(Answer::Fetch(requests)) => {
                    job = state.begin_side_fetch(payload.token, generation, &provider, requests);
                }
                Ok(Answer::Failure(failure)) => {
                    state.fail_side(generation, failure);
                }
                Ok(Answer::Reviews(reviews)) => {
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
            send = state.take_pending_send();
            act = state.take_pending_act();
        }
        if let Some(job) = job {
            crate::bridge::ComparisonBridge::start_fetch(cx, job);
        }
        if let Some(send) = send {
            crate::bridge::ComparisonBridge::start_send(cx, send);
        }
        if let Some(act) = act {
            crate::bridge::ComparisonBridge::start_act(cx, act);
        }
        crate::bridge::ComparisonBridge::notify_owner(cx);
        cx.refresh_windows();
    }
    answered
}

/// The runtime's callback arguments carry no objects, so structure crosses as
/// JSON the script parses.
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

fn empty() -> AnyElement {
    div().into_any_element()
}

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
