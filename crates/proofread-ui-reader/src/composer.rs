use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _},
    input::{Escape, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};

use gpui_kit::base::StyledExt as _;
use proofread_ui_text::MarkdownField;

use crate::pick::LinePick;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Line,
    File,
    Change,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Site {
    Line(LinePick),
    File(String),
    Change,
}

#[derive(Clone, Debug)]
pub struct Switch {
    pub scope: Scope,
    pub line: Option<String>,
}

#[derive(Clone)]
pub struct ComposerView {
    pub input: Entity<TextareaState>,
    pub heading: String,
    pub site: Site,
    pub switch: Option<Switch>,
    pub place: Option<String>,
    pub suggestion: Option<String>,
    /// How many lines a suggestion would replace.
    pub suggestable: usize,
    pub problem: Option<String>,
    pub waiting: Vec<Scope>,
}

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) type ScopeHandler = Rc<dyn Fn(Scope, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct Handlers {
    pub scope: ScopeHandler,
    pub save: Handler,
    pub suggest: Handler,
    pub discard: Handler,
    pub close: Handler,
}

pub(crate) const COMPOSER_ID: &str = "proofread-composer";

pub fn render(
    view: &ComposerView,
    handlers: &Handlers,
    sentinel: AnyElement,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let scope_buttons = view.switch.as_ref().map(|switch| {
        let segment =
            |id: &'static str, scope: Scope, label: String, available: bool, waiting: bool| {
                crate::chosen::option(Toggle::new(id).label(label), switch.scope == scope, theme)
                    .disabled(!available)
                    .when(waiting, |toggle| toggle.tooltip("A draft is waiting here"))
            };
        let choose = handlers.scope.clone();
        let waits = |scope: Scope| view.waiting.contains(&scope);
        crate::chosen::keeps_keyboard(div().id("proofread-composer-scope"))
            .role(Role::Group)
            .test_support()
            .aria_label("What the finding is about")
            .child(
                ToggleGroup::new("proofread-composer-scope-group")
                    .segmented()
                    .single()
                    .outline()
                    .small()
                    .on_click(move |checks, window, cx| {
                        let scopes = [Scope::Line, Scope::File, Scope::Change];
                        if let Some(scope) =
                            crate::chosen::pressed(checks).and_then(|at| scopes.get(at))
                        {
                            choose(*scope, window, cx);
                        }
                    })
                    .child(segment(
                        "proofread-composer-scope-line",
                        Scope::Line,
                        switch.line.clone().unwrap_or_else(|| "Line".to_owned()),
                        switch.line.is_some(),
                        waits(Scope::Line),
                    ))
                    .child(segment(
                        "proofread-composer-scope-file",
                        Scope::File,
                        "The file".to_owned(),
                        true,
                        waits(Scope::File),
                    ))
                    .child(segment(
                        "proofread-composer-scope-change",
                        Scope::Change,
                        "The whole change".to_owned(),
                        true,
                        waits(Scope::Change),
                    )),
            )
    });
    let suggestable = view.suggestable;
    let footer = format!(
        "Markdown · {} keeps your text",
        proofread_keys::escape_text(cx)
    );
    let save_key = proofread_keys::save_cap(cx);
    let (save, suggest, discard, close) = (
        handlers.save.clone(),
        handlers.suggest.clone(),
        handlers.discard.clone(),
        handlers.close.clone(),
    );
    let close_key = close.clone();
    let look = proofread_theme::look(cx);
    let heading = proofread_ui_text::card::band(div(), look.note, false, cx)
        .child(
            Icon::new(IconName::MessageSquare)
                .size_3p5()
                .text_color(look.finding),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_semibold()
                .text_color(look.finding)
                .child(view.heading.clone()),
        )
        .when(suggestable > 0, |band| {
            band.child(
                Button::new("proofread-composer-suggest-change")
                    .small()
                    .ghost()
                    .label("Suggest change")
                    .accessibility_label("Suggest change")
                    .tooltip(if suggestable > 1 {
                        "Copy the lines into a suggestion block to edit"
                    } else {
                        "Copy the line into a suggestion block to edit"
                    })
                    .on_click(move |_: &ClickEvent, window, cx| suggest(window, cx)),
            )
        })
        .child(
            Button::new("proofread-composer-close")
                .small()
                .ghost()
                .label("Keep draft")
                .accessibility_label("Close and keep this text")
                .tooltip("Close. Your text is kept")
                .on_click(move |_: &ClickEvent, window, cx| close(window, cx)),
        );
    let about = (scope_buttons.is_some() || view.place.is_some()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(scope_buttons)
            .children(view.place.clone().map(|place| {
                div()
                    .id("proofread-composer-place")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(place.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(place)
            }))
    });
    let card = div()
        .id(COMPOSER_ID)
        .role(Role::Group)
        .test_support()
        .aria_label(view.heading.clone())
        .relative()
        // The text field's Escape reaches here when it has nothing of its own
        // to dismiss.
        .on_action(move |_: &Escape, window, cx| close_key(window, cx));
    let card = proofread_ui_text::card::frame(card, true, cx)
        .child(sentinel)
        .child(heading)
        .child(
            proofread_ui_text::card::part(true, cx)
                .children(about)
                .children(view.suggestion.clone().map(|banner| {
                    div()
                        .id("proofread-composer-suggestion")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(banner.clone())
                        .text_size(proofread_theme::BODY)
                        .font_medium()
                        .text_color(theme.warning)
                        .child(banner)
                }))
                // A finding has no use for a tab character, so off a list line Tab and
                // Shift+Tab leave the field for the next and the previous control.
                .child(
                    MarkdownField::new(&view.input)
                        .accessibility_id("proofread-composer-text")
                        .aria_label("Finding text")
                        .tab_moves_focus(),
                )
                .children(view.problem.clone().map(|problem| {
                    div()
                        .id("proofread-composer-problem")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(problem.clone())
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.danger)
                        .child(problem)
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("proofread-composer-keep")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(footer.clone())
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(footer),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("proofread-composer-discard")
                                .small()
                                .outline()
                                .label("Discard")
                                .accessibility_label("Discard this text")
                                .on_click(move |_: &ClickEvent, window, cx| discard(window, cx)),
                        )
                        .child(
                            Button::new("proofread-composer-save")
                                .small()
                                .primary()
                                .label("Save finding")
                                .accessibility_label("Save finding")
                                .when_some(save_key, |button, key| {
                                    button.child(div().ml_1().child(key))
                                })
                                .on_click(move |_: &ClickEvent, window, cx| save(window, cx)),
                        ),
                ),
        );
    if matches!(view.site, Site::Change) {
        card.into_any_element()
    } else {
        proofread_ui_text::card::ground_in_diff(cx)
            .child(card)
            .into_any_element()
    }
}
