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

use crate::analyzer::{
    ANALYZER_COMPONENT, ANALYZER_CONTRACT_VERSION, ANALYZER_HOST_FUNCTION, PendingAsk,
};

#[derive(Clone)]
pub(crate) struct AnalyzerPayload {
    pub(crate) analyzer: String,
    pub(crate) token: u64,
    compute: u64,
}

pub(crate) fn register(registry: &mut ComponentRegistry) -> Result<(), RegistryError> {
    registry
        .register(
            ComponentDescriptor::new(ANALYZER_COMPONENT, Arc::new(AnalyzerMaterializer))
                .with_constructors(vec![ConstructorDescriptor::new(
                    ANALYZER_COMPONENT,
                    vec![
                        ArgumentDescriptor::new("analyzer", ArgumentSchema::String),
                        ArgumentDescriptor::new("token", ArgumentSchema::Number),
                        ArgumentDescriptor::new(
                            "compute",
                            ArgumentSchema::Callback(
                                "(request: number, contract: number, document: string) => object | null",
                            ),
                        ),
                    ],
                    |arguments| match arguments {
                        [
                            ComponentArgument::String(analyzer),
                            ComponentArgument::Number(token),
                            ComponentArgument::Callback(compute),
                        ] if !analyzer.trim().is_empty()
                            && token.is_finite()
                            && token.fract() == 0.
                            && *token >= 1. =>
                        {
                            Ok(ComponentPayload::new(AnalyzerPayload {
                                analyzer: analyzer.clone(),
                                token: *token as u64,
                                compute: *compute,
                            }))
                        }
                        _ => Err(format!(
                            "{ANALYZER_COMPONENT} expects an analyzer id, the load token \
                             returned by {ANALYZER_HOST_FUNCTION}, and an analysis function"
                        )),
                    },
                )])
                .with_documentation(
                    "The host's analyzer surface: pass the load token and an analysis function; \
                     the host supplies the run's request and validates the result.",
                ),
        )
        .map(|_| ())
}

struct AnalyzerMaterializer;

impl ComponentMaterializer for AnalyzerMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let payload = request
            .payload()
            .downcast_ref::<AnalyzerPayload>()
            .ok_or_else(|| {
                anyhow::anyhow!("{ANALYZER_COMPONENT} received an incompatible payload")
            })?
            .clone();
        let compute =
            request.resolve_data_callback(&ComponentArgument::Callback(payload.compute))?;
        let style = request.take_style();
        Ok(AnalyzerHost {
            payload,
            compute,
            style,
        }
        .into_any_element())
    }
}

#[derive(IntoElement)]
struct AnalyzerHost {
    payload: AnalyzerPayload,
    compute: ComponentDataCallback,
    style: gpui_kit::StyleRefinement,
}

impl RenderOnce for AnalyzerHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let body = render_surface(&self.payload, &self.compute, window, cx);
        let mut host = div().w_full().min_h_0().flex_shrink_0().child(body);
        host.style().refine(&self.style);
        host
    }
}

fn render_surface(
    payload: &AnalyzerPayload,
    compute: &ComponentDataCallback,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(bridge) = crate::bridge::ComparisonBridge::state(cx) else {
        return message(
            "proofread-plugin-analyzer-unavailable",
            "The analyzer bridge is not installed.",
            true,
            cx,
        );
    };

    crate::unseen::keep_analyzer(payload, compute, window, cx);

    // One coherent snapshot, released before the plugin runs.
    let (title, ask): (Option<String>, Option<PendingAsk>) = {
        let state = bridge.borrow();
        (
            state
                .analyzer(&payload.analyzer)
                .filter(|_| state.analyzer_session(&payload.analyzer) == payload.token)
                .map(|analyzer| analyzer.title().to_owned()),
            state.pending_analysis(&payload.analyzer, payload.token),
        )
    };
    let Some(title) = title else {
        return message(
            "proofread-plugin-analyzer-stale",
            "This analyzer belongs to a plugin that is no longer loaded.",
            true,
            cx,
        );
    };
    let Some(ask) = ask else {
        return message(
            "proofread-plugin-analyzer-idle",
            &format!("The {title} analyzer is ready."),
            false,
            cx,
        );
    };

    let pending = answer_ask(&bridge, payload, compute, ask, window, cx);
    let text = if pending {
        format!("The {title} analyzer is working.")
    } else {
        format!("The {title} analyzer answered.")
    };
    message("proofread-plugin-analyzer-answered", &text, false, cx)
}

/// Tells whether the plugin still works on it.
pub(crate) fn answer_ask(
    bridge: &std::rc::Rc<std::cell::RefCell<crate::bridge::BridgeState>>,
    payload: &AnalyzerPayload,
    compute: &ComponentDataCallback,
    ask: PendingAsk,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let arguments = [
        ComponentCallbackArgument::Number(ask.generation as f64),
        ComponentCallbackArgument::Number(f64::from(ANALYZER_CONTRACT_VERSION)),
        ComponentCallbackArgument::String(ask.json),
    ];
    let answer = compute.snapshot_with(&arguments, window, cx);
    if answer.as_ref().is_err_and(crate::unseen::is_outdated) {
        return true;
    }
    let answer = answer.map_err(|error| crate::failure::message_of(&error));
    let pending = matches!(answer, Ok(ComponentDataValue::Null));
    let changed = bridge
        .borrow_mut()
        .answer_analysis(payload.token, ask.generation, answer);
    if changed {
        // A run that is still waiting asks for nothing, so it cannot loop.
        crate::bridge::ComparisonBridge::notify_owner(cx);
        cx.refresh_windows();
    }
    pending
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
