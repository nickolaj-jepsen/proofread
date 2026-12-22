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
use proofread_review::{Finding, FindingId, FindingTarget, Shown, lines_words};
use proofread_ui_text::comment_with_suggestions;

use crate::EditFinding;
use crate::words::{edited_note, moved_from, place, provided, update_note, written_on_note};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stand {
    pub words: String,
    pub link: Option<String>,
    pub provider: Option<String>,
    pub notes: Vec<String>,
    pub of_files: bool,
}

pub type Stands = Rc<std::collections::BTreeMap<FindingId, Stand>>;

pub type FindingHandler = Rc<dyn Fn(&FindingId, &mut Window, &mut App)>;

pub(crate) type ActionHandler = Rc<dyn Fn(&FindingId, &str, &mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOffer {
    pub key: String,
    pub title: String,
    pub provider: String,
}

#[derive(Clone)]
pub struct CardHandlers {
    pub edit: FindingHandler,
    pub remove: FindingHandler,
    pub place: FindingHandler,
    pub keep: FindingHandler,
    pub stands: Stands,
    pub offers: Rc<Vec<ActionOffer>>,
    pub run: ActionHandler,
    pub key_context: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    InDiff,
    Pinned,
}

pub fn card_id(id: &FindingId) -> ElementId {
    ElementId::Name(format!("proofread-finding/{}", id.as_str()).into())
}

pub fn whose(finding: &Finding) -> String {
    match finding.origin() {
        Some(origin) => format!("From the plugin {}, run {}", origin.title(), origin.run()),
        None => "Your finding".to_owned(),
    }
}

fn title(finding: &Finding) -> String {
    let mut words = whose(finding);
    match finding.shown() {
        Shown::Comparison => words.push_str(" on the whole change"),
        Shown::File(_) => words.push_str(" on the file"),
        Shown::Unmatched(_) => words.push_str(" · not found in this review"),
        // The card hangs under the last line, which names the only one.
        Shown::Line(_, line) if line.first() < line.line() => {
            words.push_str(&format!(" on {}", lines_words(line.first(), line.line())));
        }
        Shown::Line(..) => {}
    }
    words
}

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

fn moved_note(finding: &Finding) -> Option<String> {
    moved_from(finding).map(|from| format!("Moved from {from} by the update."))
}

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
    let replaced = match finding.target() {
        FindingTarget::Line(_, line) => Some(line.run().map(str::to_owned).collect::<Vec<_>>()),
        _ => None,
    };
    let heading_words = title(finding);
    let look = proofread_theme::look(cx);
    let heading = proofread_ui_text::card::band(div(), look.note, false, cx)
        .child(
            Icon::new(IconName::MessageSquare)
                .size_3p5()
                .text_color(look.finding),
        )
        .child(
            div()
                .id(key("whose"))
                .role(Role::Label)
                .test_support()
                .aria_label(heading_words.clone())
                .flex_1()
                .min_w_0()
                .font_semibold()
                .text_color(look.finding)
                .child(heading_words),
        )
        .child(
            Button::new(key("edit"))
                .small()
                .ghost()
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
        );
    let card = div()
        .id(card_id(&id))
        .role(Role::Group)
        .test_support()
        .aria_label(name(finding));
    // A set width would keep the diff's margins from widening the card.
    let card = proofread_ui_text::card::frame(card, false, cx)
        .when(frame != Frame::InDiff, |card| card.w_full())
        .child(heading)
        .child(
            proofread_ui_text::card::part(true, cx)
                .child(
                    div()
                        .id(key("words"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(finding.text().to_owned())
                        .min_w_0()
                        .w_full()
                        .child(comment_with_suggestions(
                            &format!("proofread-finding-words-text/{}", id.as_str()),
                            finding.text(),
                            replaced.as_deref(),
                            cx,
                        )),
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
                                    .on_click(move |_: &ClickEvent, window, cx| {
                                        handler(&id, window, cx)
                                    }),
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
                                    .on_click(move |_: &ClickEvent, window, cx| {
                                        handler(&id, window, cx)
                                    }),
                            )
                        }),
                ),
        );
    match frame {
        Frame::InDiff => proofread_ui_text::card::ground_in_diff(cx)
            .child(card)
            .into_any_element(),
        Frame::Pinned => proofread_ui_text::card::in_list()
            .child(card)
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_named_after_its_finding() {
        assert_eq!(
            card_id(&FindingId::new("finding-7")),
            ElementId::Name("proofread-finding/finding-7".into())
        );
    }
}
