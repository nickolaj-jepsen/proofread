//! The card a finding is shown on in the diff: whose it is, its words in full,
//! where it stands, an Edit control and a menu for the rest.
//!
//! The card is drawn under its line, under its file's header, or pinned above
//! the first file for a finding on the whole change. It says nothing about
//! privacy and has no destination control: where findings go is decided once,
//! when the review is finished. What is sent and what is only a note is the
//! finish panel's business, not the card's.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};
use proofread_review::{Carried, CarriedPlace, Finding, FindingId, FindingTarget, Shown};

use crate::findings::{
    ActionHandler, ActionOffer, FindingHandler, Stand, Stands, edited_note, place, update_note,
    written_on_note,
};

/// What each control of a finding's card does.
#[derive(Clone)]
pub(crate) struct CardHandlers {
    pub(crate) edit: FindingHandler,
    pub(crate) remove: FindingHandler,
    /// Place an unmatched line finding on the line selected in the diff.
    pub(crate) place: FindingHandler,
    /// Keep an unmatched finding as it is.
    pub(crate) keep: FindingHandler,
    /// Where each finding stands.
    pub(crate) stands: Stands,
    /// The actions loaded plugins offer on a finding, and what choosing one asks
    /// for.
    pub(crate) offers: Rc<Vec<ActionOffer>>,
    pub(crate) run: ActionHandler,
}

/// Where a card is drawn, which decides how it is framed. In the diff the Kit
/// frames every card itself; in the strip above the first file the card draws
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    InDiff,
    Pinned,
}

/// The identity of a finding's card.
pub(crate) fn card_id(id: &FindingId) -> ElementId {
    ElementId::Name(format!("proofread-finding/{}", id.as_str()).into())
}

/// What the card calls whose the finding is: "Your finding", or the plugin and
/// run that contributed it.
pub(crate) fn whose(finding: &Finding) -> String {
    match finding.origin() {
        Some(origin) => format!("From the plugin {}, run {}", origin.title(), origin.run()),
        None => "Your finding".to_owned(),
    }
}

/// The card's title: whose it is, and what it is about when its place is not
/// plain from where it sits.
fn title(finding: &Finding) -> String {
    let mut words = whose(finding);
    match finding.shown() {
        Shown::Comparison => words.push_str(" on the whole change"),
        Shown::File(_) => words.push_str(" on the file"),
        Shown::Unmatched(_) => words.push_str(" · not found in the updated review"),
        Shown::Line(..) => {}
    }
    words
}

/// The card's accessible name: whose it is, where it is and the words in full.
pub(crate) fn name(finding: &Finding) -> String {
    match finding.origin() {
        Some(origin) => format!(
            "Finding from {} (plugin, run {}) on {}: {}",
            origin.title(),
            origin.run(),
            place(finding),
            finding.text()
        ),
        None => format!("Your finding on {}: {}", place(finding), finding.text()),
    }
}

/// Where a finding was before an update moved it, in words.
fn moved_note(finding: &Finding) -> Option<String> {
    match finding.carried().map(Carried::place) {
        Some(CarriedPlace::Line {
            moved_from: Some(from),
            ..
        }) => Some(format!("Moved from line {from} by the update.")),
        _ => None,
    }
}

/// Draw one finding's card.
pub(crate) fn render(
    finding: &Finding,
    frame: Frame,
    handlers: &CardHandlers,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let id = finding.id().clone();
    let stand: Stand = handlers.stands.get(&id).cloned().unwrap_or_else(|| Stand {
        words: "Not sent".to_owned(),
        ..Stand::default()
    });
    let unmatched = finding.is_unmatched();
    let can_place = unmatched
        && matches!(finding.target(), FindingTarget::Line(..))
        && !finding.is_kept_unmatched();
    let can_keep = unmatched && !finding.is_kept_unmatched();
    // What an update did, and what the finding was written on, where the reviewer
    // reads the finding.
    let notes: Vec<String> = [
        edited_note(finding),
        moved_note(finding),
        update_note(finding),
        written_on_note(finding),
    ]
    .into_iter()
    .flatten()
    .chain(stand.notes.iter().cloned())
    .collect();
    let key = |kind: &str| -> ElementId {
        ElementId::Name(format!("proofread-finding-{kind}/{}", id.as_str()).into())
    };
    let edit = {
        let (handler, id) = (handlers.edit.clone(), id.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| handler(&id, window, cx)
    };
    let menu_handlers = handlers.clone();
    let menu_id = id.clone();
    let stand_words = match &stand.link {
        Some(link) => format!("{} · {link}", stand.words),
        None => stand.words.clone(),
    };
    div()
        .id(card_id(&id))
        .role(Role::Group)
        .test_support()
        .aria_label(name(finding))
        .flex()
        .flex_col()
        .gap_1()
        .w_full()
        .min_w_0()
        .text_base()
        .text_color(theme.foreground)
        // A finding is tinted, as the boards draw it. In the diff it fills the
        // diff's frame around it (the Kit pads an annotation by three quarters
        // of a rem); pinned above the diff it carries its own rule.
        .when(frame == Frame::InDiff, |this| {
            this.mx(gpui_kit::rems(-0.75))
                .my(gpui_kit::rems(-0.75))
                .px_3()
                .py_2()
                .bg(crate::theme::look(cx).note)
        })
        .when(frame == Frame::Pinned, |this| {
            this.px_3()
                .py_2()
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
                .bg(crate::theme::look(cx).note)
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id(key("whose"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(title(finding))
                        .flex_1()
                        .min_w_0()
                        .font_medium()
                        .child(title(finding)),
                )
                .child(
                    Button::new(key("edit"))
                        .xsmall()
                        .outline()
                        .label("Edit")
                        .accessibility_label("Edit this finding")
                        .tooltip_with_action(
                            "Edit this finding",
                            &crate::EditFinding,
                            Some(crate::DETAIL_KEY_CONTEXT),
                        )
                        .when_some(
                            crate::keys::key_cap(&crate::EditFinding, cx),
                            |button, key| button.child(div().ml_1().child(key)),
                        )
                        .on_click(edit),
                )
                .child(
                    Button::new(key("more"))
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::Ellipsis))
                        .accessibility_label("More about this finding")
                        .tooltip("Remove this finding, or run a plugin's action on it")
                        .dropdown_menu(move |menu, _, _| {
                            let remove = {
                                let (handler, id) = (menu_handlers.remove.clone(), menu_id.clone());
                                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                    handler(&id, window, cx)
                                }
                            };
                            let mut menu = menu.item(PopupMenuItem::new("Remove").on_click(remove));
                            if !menu_handlers.offers.is_empty() {
                                menu = menu.separator();
                            }
                            // A plugin's actions are named with their provider;
                            // core draws and orders them.
                            for offer in menu_handlers.offers.iter() {
                                let (run, id, key) = (
                                    menu_handlers.run.clone(),
                                    menu_id.clone(),
                                    offer.key.clone(),
                                );
                                menu = menu.item(
                                    PopupMenuItem::new(crate::actions::provided(
                                        &offer.title,
                                        &offer.provider,
                                    ))
                                    .on_click(move |_, window, cx| run(&id, &key, window, cx)),
                                );
                            }
                            menu
                        }),
                ),
        )
        .child(
            div()
                .id(key("words"))
                .role(Role::Label)
                .test_support()
                .aria_label(finding.text().to_owned())
                .min_w_0()
                .w_full()
                .child(finding.text().to_owned()),
        )
        .children(notes.into_iter().enumerate().map(|(index, note)| {
            div()
                .id(ElementId::Name(
                    format!("proofread-finding-note{index}/{}", id.as_str()).into(),
                ))
                .role(Role::Label)
                .test_support()
                .aria_label(note.clone())
                .text_size(crate::theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(note)
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_2()
                .child(
                    div()
                        .id(key("stands"))
                        .role(Role::Status)
                        .test_support()
                        .aria_label(stand_words)
                        .text_size(crate::theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(stand.words.clone()),
                )
                .children(stand.link.as_ref().map(|link| {
                    let address = link.clone();
                    Button::new(key("link"))
                        .xsmall()
                        .ghost()
                        .label(format!(
                            "View on {}",
                            stand.provider.as_deref().unwrap_or("the forge")
                        ))
                        .accessibility_label(format!("Open {link}"))
                        .tooltip(link.clone())
                        .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&address))
                }))
                .when(can_place, |this| {
                    let (handler, id) = (handlers.place.clone(), id.clone());
                    this.child(
                        Button::new(key("place"))
                            .xsmall()
                            .outline()
                            .label("Place on selected line")
                            .accessibility_label(
                                "Place this finding on the line selected in the diff",
                            )
                            .on_click(move |_: &ClickEvent, window, cx| handler(&id, window, cx)),
                    )
                })
                .when(can_keep, |this| {
                    let (handler, id) = (handlers.keep.clone(), id.clone());
                    this.child(
                        Button::new(key("keep"))
                            .xsmall()
                            .outline()
                            .label("Keep as it is")
                            .accessibility_label(
                                "Keep this finding as it is, not placed on any line",
                            )
                            .on_click(move |_: &ClickEvent, window, cx| handler(&id, window, cx)),
                    )
                }),
        )
        .into_any_element()
}
