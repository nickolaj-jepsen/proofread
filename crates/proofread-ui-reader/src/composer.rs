//! The composer: where a finding is written, under the line it is about.
//!
//! It is an editor placed in the diff (under a line, under a file's header, or
//! in the strip above the diff for the whole change), not a dialog, so the code
//! stays on screen while the reviewer writes. The workspace owns what is typed
//! and what the composer does; this module draws one composer from a snapshot
//! of that and reports what the reviewer asked for.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _},
    input::{Escape, IndentInline, OutdentInline, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _, rems,
};

use gpui_kit::base::StyledExt as _;

use crate::pick::LinePick;

/// What a new finding can be about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The selected line, or the last line of the selected run.
    Line,
    /// The file the line is in, or the file on show.
    File,
    /// The whole change.
    Change,
}

/// Where a composer is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Site {
    /// Under a line of a file.
    Line(LinePick),
    /// Under the header of the file at this path.
    File(String),
    /// In the strip above the diff.
    Change,
}

/// The scope switch of a composer that writes a new finding.
#[derive(Clone, Debug)]
pub struct Switch {
    pub scope: Scope,
    /// What the line segment says ("Line 214"), or `None` when there is no line
    /// to write on.
    pub line: Option<String>,
}

/// One composer as it is drawn.
#[derive(Clone)]
pub struct ComposerView {
    pub input: Entity<TextareaState>,
    /// "New finding" or "Edit finding".
    pub heading: String,
    /// Where it sits in the diff.
    pub site: Site,
    /// The scope switch, for a new finding. An edit keeps its finding's place,
    /// which it names instead.
    pub switch: Option<Switch>,
    /// For an edit: where the finding is.
    pub place: Option<String>,
    /// What the line says, for a finding on a line.
    pub quoted: Option<String>,
    /// For words a plugin's action suggested: who suggested them.
    pub suggestion: Option<String>,
    /// Why saving did not work, in words.
    pub problem: Option<String>,
    /// Whether words are waiting in the place the reviewer may switch to, by
    /// scope, so the switch can say so.
    pub waiting: Vec<Scope>,
}

/// What a composer control does when it is used.
pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// What choosing a scope does.
pub(crate) type ScopeHandler = Rc<dyn Fn(Scope, &mut Window, &mut App)>;

/// What the composer's controls ask for.
#[derive(Clone)]
pub struct Handlers {
    pub scope: ScopeHandler,
    pub save: Handler,
    pub discard: Handler,
    pub close: Handler,
}

/// The identity of the composer's annotation in the diff and of its root.
pub(crate) const COMPOSER_ID: &str = "proofread-composer";

/// Draw the composer. `sentinel` reports whether it is on screen.
pub fn render(
    view: &ComposerView,
    handlers: &Handlers,
    sentinel: AnyElement,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let scope_buttons = view.switch.as_ref().map(|switch| {
        // An option is named by its words. That a draft waits there is its
        // description and its tooltip.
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
                    .xsmall()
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
    let save_key = proofread_keys::save_cap(cx);
    let (save, discard, close) = (
        handlers.save.clone(),
        handlers.discard.clone(),
        handlers.close.clone(),
    );
    div()
        .id(COMPOSER_ID)
        .role(Role::Group)
        .test_support()
        .aria_label(view.heading.clone())
        .relative()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .max_w(rems(48.))
        // The text field's Escape reaches here when it has nothing of its own
        // to dismiss: the composer closes, and what was typed is kept.
        .on_action(move |_: &Escape, window, cx| close(window, cx))
        .child(sentinel)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .child(view.heading.clone()),
                )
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
                })),
        )
        .children(view.suggestion.clone().map(|banner| {
            div()
                .id("proofread-composer-suggestion")
                .role(Role::Status)
                .test_support()
                .aria_label(banner.clone())
                .text_base()
                .font_medium()
                .text_color(theme.warning)
                .child(banner)
        }))
        .children(view.quoted.clone().map(|quoted| {
            div()
                .id("proofread-composer-line")
                .role(Role::Label)
                .test_support()
                .aria_label(format!("The line says: {quoted}"))
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .bg(theme.muted)
                .text_size(proofread_theme::SMALL)
                .font_family(theme.mono_font_family.clone())
                .truncate()
                .child(quoted)
        }))
        // A finding has no use for a tab character, so Tab and Shift+Tab leave
        // the field for the next and the previous control (Discard and Save
        // after it, the scope switch before it).
        .child(
            div()
                .capture_action(|_: &IndentInline, window, cx| {
                    window.focus_next(cx);
                    cx.stop_propagation();
                })
                .capture_action(|_: &OutdentInline, window, cx| {
                    window.focus_prev(cx);
                    cx.stop_propagation();
                })
                .child(
                    Textarea::new(&view.input)
                        .accessibility_id("proofread-composer-text")
                        .aria_label("Finding text")
                        .h(rems(6.)),
                ),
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
                        .aria_label("Esc closes and keeps this text")
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .children(proofread_keys::escape_cap(cx))
                        .child("closes and keeps this text"),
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
        )
        .into_any_element()
}
