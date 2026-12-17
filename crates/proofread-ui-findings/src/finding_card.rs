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

use crate::EditFinding;
use crate::words::{edited_note, place, provided, update_note, written_on_note};

/// Where one finding stands, ready to draw on its card: the first thing said,
/// the link when it is on the forge, and what else the reviewer should read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stand {
    /// "Not sent", "On GitHub since 26 Nov 2026", "Not confirmed".
    pub words: String,
    /// The address of the review the finding was sent in, when it was.
    pub link: Option<String>,
    /// The forge's name, for the link's label.
    pub provider: Option<String>,
    /// Further lines: edited since it was sent, an attempt not confirmed, words
    /// kept for a new edit.
    pub notes: Vec<String>,
    /// Whether the review is of uncommitted files, whose revisions have ids the
    /// reviewer cannot look up.
    pub of_files: bool,
}

/// The stands of every finding of the open draft.
pub type Stands = Rc<std::collections::BTreeMap<FindingId, Stand>>;

/// What a card's buttons ask for, by finding.
pub type FindingHandler = Rc<dyn Fn(&FindingId, &mut Window, &mut App)>;

/// What a card's plugin action buttons ask for, by finding and action key.
pub(crate) type ActionHandler = Rc<dyn Fn(&FindingId, &str, &mut Window, &mut App)>;

/// One action a loaded plugin offers on a finding: its name, and who provides
/// it. Core draws the button; the plugin only answers the question it asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOffer {
    /// The action's key (`plugin/id`).
    pub key: String,
    pub title: String,
    /// The name of the plugin that provides it.
    pub provider: String,
}

/// What each control of a finding's card does.
#[derive(Clone)]
pub struct CardHandlers {
    pub edit: FindingHandler,
    pub remove: FindingHandler,
    /// Place an unmatched line finding on the line selected in the diff.
    pub place: FindingHandler,
    /// Keep an unmatched finding as it is.
    pub keep: FindingHandler,
    /// Where each finding stands.
    pub stands: Stands,
    /// The actions loaded plugins offer on a finding, and what choosing one asks
    /// for.
    pub offers: Rc<Vec<ActionOffer>>,
    pub run: ActionHandler,
    /// The key context the Edit control's tooltip reads [`EditFinding`]'s key
    /// in: the diff's, where the card is drawn.
    pub key_context: &'static str,
}

/// Where a card is drawn, which decides how it is framed. In the diff the Kit
/// frames every card itself; in the strip above the first file the card draws
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    InDiff,
    Pinned,
}

/// The identity of a finding's card.
pub fn card_id(id: &FindingId) -> ElementId {
    ElementId::Name(format!("proofread-finding/{}", id.as_str()).into())
}

/// What the card calls whose the finding is: "Your finding", or the plugin and
/// run that contributed it.
pub fn whose(finding: &Finding) -> String {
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
pub fn name(finding: &Finding) -> String {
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
pub fn render(finding: &Finding, frame: Frame, handlers: &CardHandlers, cx: &App) -> AnyElement {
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
        written_on_note(finding, stand.of_files),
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
        // Its leading edge is in the findings' own colour, so a finding never
        // reads as part of the code around it.
        .when(frame == Frame::InDiff, |this| {
            this.mx(gpui_kit::rems(-0.75))
                .my(gpui_kit::rems(-0.75))
                .px_3()
                .py_2()
                .border_l_4()
                .border_color(proofread_theme::look(cx).finding)
                .bg(proofread_theme::look(cx).note)
        })
        .when(frame == Frame::Pinned, |this| {
            this.px_3()
                .py_2()
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
                .bg(proofread_theme::look(cx).note)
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
                        .text_color(proofread_theme::look(cx).finding)
                        .child(title(finding)),
                )
                .child(
                    Button::new(key("edit"))
                        .small()
                        .outline()
                        .label("Edit")
                        .accessibility_label("Edit this finding")
                        .tooltip_with_action(
                            "Edit this finding",
                            &EditFinding,
                            Some(handlers.key_context),
                        )
                        .when_some(proofread_keys::key_cap(&EditFinding, cx), |button, key| {
                            button.child(div().ml_1().child(key))
                        })
                        .on_click(edit),
                )
                .child(
                    Button::new(key("more"))
                        .small()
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
                                    PopupMenuItem::new(provided(&offer.title, &offer.provider))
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
                .text_size(proofread_theme::SMALL)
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
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(stand.words.clone()),
                )
                .children(stand.link.as_ref().map(|link| {
                    let address = link.clone();
                    Button::new(key("link"))
                        .small()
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
                            .small()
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
                            .small()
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The card's identity is what the diff's annotations and the window's
    /// tests find it by.
    #[test]
    fn a_card_is_named_after_its_finding() {
        assert_eq!(
            card_id(&FindingId::new("finding-7")),
            ElementId::Name("proofread-finding/finding-7".into())
        );
    }
}
