use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{Escape, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::Popover,
    scroll::ScrollableElement as _,
    tooltip::Tooltip,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Div, ElementId, Entity, FocusHandle,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Rems, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, img,
    prelude::FluentBuilder as _, rems,
};
use proofread_keys::key_text;
use proofread_review_discussion::{Reaction, ThreadComment, ThreadId};
use proofread_ui_text::MarkdownField;

use crate::discussion::{
    AskHandler, Notice, ReactionOffer, ReplyOutcome, ReplySettle, SettleHandler, ShownThread,
    ThreadAsk, ThreadHandler, ToggleHandler, UnconfirmedReply, comment_count, comment_line,
    epoch_seconds, first_words, heading, time_words,
};

pub(crate) const FOLD_AFTER: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    InDiff,
    Column,
}

#[derive(Clone)]
pub enum ReplyStage {
    Writing { problem: Option<String> },
    Working(String),
    Confirm(Confirmation),
}

#[derive(Clone)]
pub struct Confirmation {
    pub account: String,
    pub request: String,
    pub text: String,
}

#[derive(Clone)]
pub struct ReplyView {
    pub thread: ThreadId,
    pub input: Entity<TextareaState>,
    pub stage: ReplyStage,
    pub focus: FocusHandle,
    pub subject: String,
    pub place: String,
    pub destination: String,
    pub details_open: bool,
    pub details: ToggleHandler,
    pub warning: Option<String>,
    /// Why no reply can be sent from the account there is, or from none.
    pub account_problem: Option<String>,
    pub provider: String,
    /// Whether posting resolves the thread too; `None` where it is not offered.
    pub also_resolve: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageKind {
    Writing,
    Working,
    Confirm,
}

impl ReplyView {
    pub fn look(&self) -> (StageKind, Option<&str>) {
        match &self.stage {
            ReplyStage::Writing { problem } => (StageKind::Writing, problem.as_deref()),
            ReplyStage::Working(words) => (StageKind::Working, Some(words)),
            ReplyStage::Confirm(_) => (StageKind::Confirm, None),
        }
    }
}

#[derive(Clone)]
pub struct Handlers {
    pub reply: ThreadHandler,
    pub select: ThreadHandler,
    pub settle: SettleHandler,
    /// Show the comments between the first and the last in full, or on one line
    /// each.
    pub fold: ThreadHandler,
    /// Fold the whole thread to one line, or open it.
    pub collapse: ThreadHandler,
    pub ask: AskHandler,
    pub review: ThreadHandler,
    pub post: ThreadHandler,
    pub back: ThreadHandler,
    pub close: ThreadHandler,
    pub connect: ThreadHandler,
}

pub struct Card<'a> {
    pub scope: &'static str,
    pub shown: &'a ShownThread,
    pub frame: Frame,
    /// Seconds since the epoch, for relative times.
    pub now: i64,
    /// Folded to one line.
    pub folded: bool,
    /// The comments between the first and the last are shown in full.
    pub unfolded: bool,
    pub reply: Option<&'a ReplyView>,
    pub sentinel: Option<AnyElement>,
}

fn initials(author: &str) -> String {
    author
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// What every part of one card is drawn from.
#[derive(Clone, Copy)]
struct Parts<'a> {
    scope: &'static str,
    shown: &'a ShownThread,
    now: i64,
    handlers: &'a Handlers,
}

impl Parts<'_> {
    fn key(&self, kind: &str) -> ElementId {
        ElementId::Name(self.name(kind).into())
    }

    fn name(&self, kind: &str) -> String {
        format!(
            "proofread-{}-{kind}/{}",
            self.scope,
            self.shown.thread.id().as_str()
        )
    }

    fn comment_name(&self, kind: &str, comment: &ThreadComment) -> String {
        format!("{}/{}", self.name(kind), comment.id())
    }

    fn comment_key(&self, kind: &str, comment: &ThreadComment) -> ElementId {
        ElementId::Name(self.comment_name(kind, comment).into())
    }

    fn age(&self, comment: &ThreadComment) -> String {
        epoch_seconds(comment.created_at()).map_or_else(
            || time_words(comment.created_at()),
            |then| proofread_clock::relative(self.now, then),
        )
    }

    fn on(&self, handler: &ThreadHandler) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let (handler, thread) = (handler.clone(), self.shown.thread.id().clone());
        move |_, window, cx| handler(&thread, window, cx)
    }

    fn ask(&self, ask: ThreadAsk) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let (handler, thread) = (self.handlers.ask.clone(), self.shown.thread.id().clone());
        move |_, window, cx| handler(&thread, ask.clone(), window, cx)
    }
}

pub fn render(card: Card<'_>, handlers: &Handlers, cx: &App) -> AnyElement {
    let Card {
        scope,
        shown,
        frame,
        now,
        folded,
        unfolded,
        reply,
        sentinel,
    } = card;
    let theme = cx.theme();
    let held_open = reply.is_some() || shown.needs_eyes();
    let folded = folded && !held_open;
    let parts = Parts {
        scope,
        shown,
        now,
        handlers,
    };
    let id = shown.thread.id();
    let (select, thread) = (handlers.select.clone(), id.clone());
    let base = div()
        .id(ElementId::Name(
            format!("proofread-{scope}/{}", id.as_str()).into(),
        ))
        .role(Role::Group)
        .test_support()
        .aria_label(crate::discussion::thread_label(shown))
        .on_click(move |_: &ClickEvent, window, cx| select(&thread, window, cx));
    let base = proofread_ui_text::card::frame(base, shown.selected, cx);
    let card = if folded {
        base.child(folded_line(parts, cx))
    } else {
        let mut sections: Vec<AnyElement> = Vec::new();
        if frame == Frame::Column {
            let words = shown.place();
            sections.push(
                div()
                    .id(parts.key("place"))
                    .role(Role::Label)
                    .test_support()
                    .aria_label(words.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(words)
                    .into_any_element(),
            );
        }
        sections.extend(comments(parts, unfolded, cx));
        sections.extend(state_notes(parts, reply.is_some(), cx));
        match reply {
            Some(reply) => sections.push(reply_area(reply, handlers, sentinel, cx)),
            None if shown.selected => sections.extend(answer_row(parts, cx)),
            None => {}
        }
        base.child(heading_band(parts, reply.is_some(), held_open, cx))
            .children(sections.into_iter().enumerate().map(|(index, section)| {
                proofread_ui_text::card::part(index == 0, cx).child(section)
            }))
    };
    match frame {
        Frame::InDiff => proofread_ui_text::card::ground_in_diff(cx)
            .child(card)
            .into_any_element(),
        Frame::Column => div().px_2().py_1().child(card.w_full()).into_any_element(),
    }
}

fn fold_button(parts: Parts<'_>, folded: bool) -> Button {
    let collapse = parts.on(&parts.handlers.collapse);
    Button::new(parts.key("collapse"))
        .small()
        .ghost()
        .icon(
            Icon::new(if folded {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .size_3p5(),
        )
        .accessibility_label(if folded {
            "Open this thread"
        } else {
            "Fold this thread to one line"
        })
        .tooltip(if folded { "Open" } else { "Fold to one line" })
        .on_click(move |event, window, cx| {
            // A click that reaches the card chooses the thread, and that opens
            // it.
            if !folded {
                cx.stop_propagation();
            }
            collapse(event, window, cx);
        })
}

fn state_icon(shown: &ShownThread, cx: &App) -> Icon {
    Icon::new(if shown.thread.is_resolved() {
        IconName::CircleCheck
    } else {
        IconName::MessageCircle
    })
    .size_3p5()
    .text_color(cx.theme().muted_foreground)
}

/// The whole thread on one line: what it asked when it is resolved, what was
/// said last when it is not.
fn folded_line(parts: Parts<'_>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let shown = parts.shown;
    let resolved = shown.thread.state().filter(|state| state.resolved);
    let comment = if resolved.is_some() {
        shown.thread.root()
    } else {
        shown
            .thread
            .comments()
            .last()
            .unwrap_or_else(|| shown.thread.root())
    };
    let count = comment_count(&shown.thread);
    let mut aside = match resolved {
        Some(state) => match &state.by {
            Some(by) => format!("by {by} · {count}"),
            None => count,
        },
        None => format!("{count} · {}", parts.age(comment)),
    };
    if shown.unsent.is_some() {
        aside = format!("Unsent reply · {aside}");
    }
    let words = first_words(comment.body(), 200);
    let said = format!(
        "{}{}: {words} · {aside}",
        if resolved.is_some() { "Resolved. " } else { "" },
        comment.author()
    );
    proofread_ui_text::card::band(div(), proofread_theme::look(cx).panel, true, cx)
        .child(fold_button(parts, true))
        .child(state_icon(shown, cx))
        .child(
            div()
                .id(parts.key("folded"))
                .role(Role::Label)
                .test_support()
                .aria_label(said)
                .flex()
                .flex_1()
                .items_center()
                .gap_2()
                .min_w_0()
                .children(resolved.map(|_| div().flex_none().font_semibold().child("Resolved")))
                .child(
                    div()
                        .flex_none()
                        .when(resolved.is_none(), |name| name.font_semibold())
                        .child(if resolved.is_some() {
                            format!("{}:", comment.author())
                        } else {
                            comment.author().to_owned()
                        }),
                )
                .child(div().flex_1().min_w_0().truncate().child(words))
                .child(
                    div()
                        .flex_none()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(aside),
                ),
        )
        .into_any_element()
}

fn heading_band(parts: Parts<'_>, replying: bool, held_open: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let shown = parts.shown;
    let words = heading(shown);
    let fill = if shown.selected {
        theme.background.blend(theme.list_active.opacity(0.5))
    } else {
        proofread_theme::look(cx).panel
    };
    proofread_ui_text::card::band(div(), fill, false, cx)
        .when(!held_open, |band| band.child(fold_button(parts, false)))
        .child(state_icon(shown, cx))
        .child(
            div()
                .id(parts.key("heading"))
                .role(Role::Label)
                .test_support()
                .aria_label(words.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(words),
        )
        .when(shown.replyable && !replying && !shown.selected, |band| {
            band.child(reply_button(parts).ghost().label(reply_words(shown)))
        })
        .into_any_element()
}

fn reply_button(parts: Parts<'_>) -> Button {
    Button::new(parts.key("reply"))
        .small()
        .accessibility_label(format!("Reply in this thread on {}", parts.shown.provider))
        .on_click(parts.on(&parts.handlers.reply))
}

fn reply_words(shown: &ShownThread) -> String {
    if shown.unsent.is_some() {
        format!("Continue reply on {}…", shown.provider)
    } else {
        format!("Reply on {}…", shown.provider)
    }
}

/// Under the chosen thread: where a reply starts, and the change of its state.
fn answer_row(parts: Parts<'_>, cx: &App) -> Option<AnyElement> {
    let shown = parts.shown;
    let resolve = resolve_button(parts);
    if !shown.replyable && resolve.is_none() {
        return None;
    }
    Some(
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(div().flex_1().min_w_0().when(shown.replyable, |row| {
                row.child(
                    reply_button(parts)
                        .outline()
                        .w_full()
                        // It stands where the field will be, so its words start where the reply's will.
                        .child(
                            div()
                                .w_full()
                                .text_color(cx.theme().muted_foreground)
                                .child(reply_words(shown)),
                        ),
                )
            }))
            .children(resolve)
            .into_any_element(),
    )
}

fn resolve_button(parts: Parts<'_>) -> Option<Button> {
    let shown = parts.shown;
    let resolved = shown.thread.state()?.resolved;
    if !shown.may_resolve {
        return None;
    }
    let provider = &shown.provider;
    let (label, said) = match (shown.resolving, resolved) {
        (Some(true), _) => ("Resolving…", format!("Resolving this thread on {provider}")),
        (Some(false), _) => (
            "Unresolving…",
            format!("Unresolving this thread on {provider}"),
        ),
        (None, false) => ("Resolve", format!("Resolve this thread on {provider}")),
        (None, true) => ("Unresolve", format!("Unresolve this thread on {provider}")),
    };
    Some(
        Button::new(parts.key("resolve"))
            .small()
            .outline()
            .label(label)
            .accessibility_label(said)
            .disabled(shown.resolving.is_some())
            .on_click(parts.ask(ThreadAsk::Resolve(!resolved))),
    )
}

/// The comments, with those between the first and the last as one line each
/// while there are many.
fn comments(parts: Parts<'_>, unfolded: bool, cx: &App) -> Vec<AnyElement> {
    let comments = parts.shown.thread.comments();
    let many = comments.len() > FOLD_AFTER;
    if !many {
        return comments
            .iter()
            .map(|comment| whole_comment(parts, comment, cx))
            .collect();
    }
    let between = &comments[1..comments.len() - 1];
    let mut sections = vec![whole_comment(parts, &comments[0], cx)];
    if unfolded {
        sections.extend(
            between
                .iter()
                .map(|comment| whole_comment(parts, comment, cx)),
        );
    } else {
        sections.extend(
            between
                .iter()
                .map(|comment| comment_line_of(parts, comment, cx)),
        );
    }
    let hidden = between.len();
    let (label, said) = if unfolded {
        (
            format!("Show {hidden} comments on one line each"),
            "Show the comments between the first and the last on one line each".to_owned(),
        )
    } else {
        (
            format!("Show {hidden} comments in full"),
            format!("Show the {hidden} comments between the first and the last in full"),
        )
    };
    sections.push(
        div()
            .flex()
            // Under the words, past the initials: the button's own padding is
            // taken back.
            .pl(rems(WORDS_FROM.0 - proofread_theme::INSET_WITHIN.0))
            .child(
                Button::new(parts.key("fold"))
                    .small()
                    .ghost()
                    .label(label)
                    .accessibility_label(said)
                    .on_click(parts.on(&parts.handlers.fold)),
            )
            .into_any_element(),
    );
    sections.push(whole_comment(parts, &comments[comments.len() - 1], cx));
    sections
}

const INITIALS: Rems = proofread_theme::at_base(21.);

/// Where a comment's words start: past the initials and the gap after them.
const WORDS_FROM: Rems = proofread_theme::at_base(31.);

fn comment_line_of(parts: Parts<'_>, comment: &ThreadComment, cx: &App) -> AnyElement {
    div()
        .id(parts.comment_key("comment-line", comment))
        .role(Role::ListItem)
        .test_support()
        .aria_label(comment_line(comment))
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .pl(WORDS_FROM)
        .child(
            div()
                .flex_none()
                .font_semibold()
                .child(comment.author().to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(first_words(comment.body(), 200)),
        )
        .child(
            div()
                .flex_none()
                .text_size(proofread_theme::SMALL)
                .text_color(cx.theme().muted_foreground)
                .child(parts.age(comment)),
        )
        .into_any_element()
}

fn whole_comment(parts: Parts<'_>, comment: &ThreadComment, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let shown = parts.shown;
    let exact = time_words(comment.created_at());
    let mut age = parts.age(comment);
    if comment.is_edited() {
        age.push_str(" · edited");
    }
    let is_author = shown.author.as_deref() == Some(comment.author());
    div()
        .id(parts.comment_key("comment", comment))
        .role(Role::ListItem)
        .test_support()
        .aria_label(comment_line(comment))
        .flex()
        .items_start()
        .gap(rems(WORDS_FROM.0 - INITIALS.0))
        .min_w_0()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(INITIALS)
                .rounded_full()
                .bg(theme.accent)
                .text_size(proofread_theme::at_base(10.))
                .text_color(theme.muted_foreground)
                .child(initials(comment.author())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_h(INITIALS)
                        .child(
                            div()
                                .id(parts.comment_key("comment-head", comment))
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .tooltip(move |window, cx| {
                                    Tooltip::new(exact.clone()).build(window, cx)
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_semibold()
                                        .child(comment.author().to_owned()),
                                )
                                .when(is_author, |head| {
                                    head.child(
                                        div()
                                            .id(parts.comment_key("comment-author", comment))
                                            .role(Role::Label)
                                            .test_support()
                                            .aria_label("Author of the pull request")
                                            .flex_none()
                                            .px_1p5()
                                            .border_1()
                                            .border_color(theme.border)
                                            .rounded(theme.radius)
                                            .text_size(proofread_theme::SMALL)
                                            .child("Author"),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(proofread_theme::SMALL)
                                        .text_color(theme.muted_foreground)
                                        .child(age),
                                ),
                        )
                        .child(div().flex_1())
                        .when(shown.selected, |head| {
                            head.children(add_reaction(parts, comment))
                                .children(comment_menu(parts, comment))
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .child(proofread_ui_text::comment_with_suggestions(
                            &parts.comment_name("comment-body", comment),
                            comment.body(),
                            shown.lines.as_ref().map(|lines| lines.as_slice()),
                            cx,
                        )),
                )
                .children(reactions(parts, comment, cx)),
        )
        .into_any_element()
}

fn comment_menu(parts: Parts<'_>, comment: &ThreadComment) -> Option<AnyElement> {
    let url = comment.url().map(str::to_owned);
    let shown = parts.shown;
    if url.is_none() && !shown.replyable {
        return None;
    }
    let provider = shown.provider.clone();
    let quote = shown
        .replyable
        .then(|| Rc::new(parts.ask(ThreadAsk::Quote(comment.id().to_owned()))));
    Some(
        Button::new(parts.comment_key("comment-more", comment))
            .small()
            .ghost()
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(format!("More about the comment by {}", comment.author()))
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                if let Some(url) = url.clone() {
                    let copied = url.clone();
                    menu = menu
                        .item(
                            PopupMenuItem::new(format!("Open on {provider}"))
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                        .item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        }));
                }
                if let Some(quote) = quote.clone() {
                    menu = menu.item(
                        PopupMenuItem::new("Quote in reply")
                            .on_click(move |event, window, cx| quote(event, window, cx)),
                    );
                }
                menu
            })
            .into_any_element(),
    )
}

fn offer<'a>(shown: &'a ShownThread, key: &str) -> Option<&'a ReactionOffer> {
    shown.reactions.iter().find(|offer| offer.key == key)
}

fn may_react(shown: &ShownThread, comment: &ThreadComment) -> bool {
    !shown.reactions.is_empty() && comment.may_react() && comment.handle().is_some()
}

fn reacting(shown: &ShownThread, comment: &ThreadComment, key: &str) -> bool {
    shown
        .reacting
        .iter()
        .any(|(at, held)| at == comment.id() && held == key)
}

/// The reactions a comment has. One the reviewer gave has a stronger edge, a
/// fill and heavier text.
fn reactions(parts: Parts<'_>, comment: &ThreadComment, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let shown = parts.shown;
    let given: Vec<(&Reaction, &ReactionOffer)> = comment
        .reactions()
        .iter()
        .filter_map(|reaction| Some((reaction, offer(shown, &reaction.key)?)))
        .collect();
    if given.is_empty() {
        return None;
    }
    Some(
        div()
            .id(parts.comment_key("reactions", comment))
            .role(Role::Group)
            .test_support()
            .aria_label("Reactions")
            .flex()
            .flex_wrap()
            .gap_1()
            .pt_1()
            .children(given.into_iter().map(|(reaction, offer)| {
                let said = reaction_words(reaction, offer);
                let busy = reacting(shown, comment, &reaction.key);
                Button::new(parts.comment_key(&format!("reaction-{}", reaction.key), comment))
                    .small()
                    .outline()
                    .rounded_full()
                    .child(sign(offer))
                    .child(div().child(reaction.count.to_string()))
                    .accessibility_label(said.clone())
                    .tooltip(said)
                    .border_color(if reaction.mine {
                        theme.input
                    } else {
                        theme.border
                    })
                    .when(reaction.mine, |chip| {
                        chip.bg(theme.foreground.opacity(0.1)).font_semibold()
                    })
                    .disabled(busy || !may_react(shown, comment))
                    .on_click(parts.ask(ThreadAsk::React {
                        comment: comment.id().to_owned(),
                        key: reaction.key.clone(),
                        add: !reaction.mine,
                    }))
            }))
            .into_any_element(),
    )
}

/// Who gave a reaction, as far as it is known.
fn reaction_words(reaction: &Reaction, offer: &ReactionOffer) -> String {
    let others = reaction.count.saturating_sub(reaction.names.len());
    let mut who = reaction.names.clone();
    if who.is_empty() {
        let mut words = format!("{}: {}", offer.name, reaction.count);
        if reaction.mine {
            words.push_str(", you among them");
        }
        return words;
    }
    if others > 0 {
        who.push(format!("{others} more"));
    }
    let mut words = format!("{}: {}", offer.name, who.join(", "));
    if reaction.mine {
        words.push_str(" (one is yours)");
    }
    words
}

/// The signs the app has pictures of. On Linux the plain glyphs of a text font
/// are drawn before the colours of an emoji font.
pub const PICTURED_SIGNS: [char; 8] = [
    '\u{1F44D}',
    '\u{1F44E}',
    '\u{1F604}',
    '\u{1F389}',
    '\u{1F615}',
    '\u{2764}',
    '\u{1F680}',
    '\u{1F440}',
];

/// Where the app's assets hold the picture of `sign`.
pub fn picture_of(sign: &str) -> Option<String> {
    let mut chars = sign.chars().filter(|c| *c != '\u{FE0F}');
    let only = chars.next().filter(|_| chars.next().is_none())?;
    PICTURED_SIGNS
        .contains(&only)
        .then(|| format!("emoji/u{:x}.svg", u32::from(only)))
}

fn sign(offer: &ReactionOffer) -> AnyElement {
    match picture_of(&offer.sign) {
        Some(picture) => img(picture)
            .size(proofread_theme::at_base(14.))
            .flex_none()
            .into_any_element(),
        None => div().child(offer.sign.clone()).into_any_element(),
    }
}

fn add_reaction(parts: Parts<'_>, comment: &ThreadComment) -> Option<AnyElement> {
    let shown = parts.shown;
    if !may_react(shown, comment) {
        return None;
    }
    let (ask, thread, id) = (
        parts.handlers.ask.clone(),
        shown.thread.id().clone(),
        comment.id().to_owned(),
    );
    let offers = shown.reactions.clone();
    let mine: Vec<String> = comment
        .reactions()
        .iter()
        .filter(|reaction| reaction.mine)
        .map(|reaction| reaction.key.clone())
        .collect();
    let name = parts.comment_name("react", comment);
    Some(
        Popover::new(parts.comment_key("react-choices", comment))
            .anchor(gpui_kit::Anchor::TopRight)
            .trigger(
                Button::new(parts.comment_key("react", comment))
                    .small()
                    .ghost()
                    .icon(Icon::new(IconName::FaceSlightlySmilingPlus))
                    .accessibility_label(format!("React to the comment by {}", comment.author()))
                    .tooltip("React"),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme();
                div().flex().gap_1().children(offers.iter().map(|offer| {
                    let is_mine = mine.contains(&offer.key);
                    let said = if is_mine {
                        format!("Take back {}", offer.name)
                    } else {
                        offer.name.clone()
                    };
                    let (ask, thread, popover) = (ask.clone(), thread.clone(), popover.clone());
                    let wanted = ThreadAsk::React {
                        comment: id.clone(),
                        key: offer.key.clone(),
                        add: !is_mine,
                    };
                    Button::new(ElementId::Name(format!("{name}/{}", offer.key).into()))
                        .small()
                        .ghost()
                        .child(sign(offer))
                        .accessibility_label(said.clone())
                        .tooltip(said)
                        .when(is_mine, |button| {
                            button.bg(theme.foreground.opacity(0.1)).font_semibold()
                        })
                        .on_click(move |_: &ClickEvent, window, cx| {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            ask(&thread, wanted.clone(), window, cx);
                        })
                }))
            })
            .into_any_element(),
    )
}

/// What the reviewer must know about this thread besides its comments.
fn state_notes(parts: Parts<'_>, replying: bool, cx: &App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let shown = parts.shown;
    let mut notes: Vec<AnyElement> = Vec::new();
    for (index, notice) in shown.notices.iter().enumerate() {
        notes.push(notice_box(parts, index, notice, cx));
    }
    if let Some(unconfirmed) = &shown.unconfirmed {
        notes.push(unconfirmed_box(parts, unconfirmed, cx));
    }
    if let Some(outcome) = &shown.outcome {
        let words = outcome.words(&shown.provider);
        let alert = !matches!(outcome, ReplyOutcome::Sent);
        notes.push(
            div()
                .id(parts.key("outcome"))
                .role(if alert { Role::Alert } else { Role::Status })
                .test_support()
                .aria_label(words.clone())
                .whitespace_normal()
                .text_size(proofread_theme::SMALL)
                .text_color(if alert {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(words)
                .into_any_element(),
        );
    }
    let quiet = |kind: &str, role: Role, said: String| {
        div()
            .id(parts.key(kind))
            .role(role)
            .test_support()
            .aria_label(said.clone())
            .whitespace_normal()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .child(said)
            .into_any_element()
    };
    if let Some(unsent) = shown
        .unsent
        .as_ref()
        .filter(|_| shown.unconfirmed.is_none() && !replying)
    {
        notes.push(quiet(
            "unsent",
            Role::Label,
            format!(
                "Unsent reply · not on {}: {}",
                shown.provider,
                first_words(unsent, 80)
            ),
        ));
    }
    if let Some(title) = shown
        .reply_unsupported
        .as_ref()
        .filter(|_| !shown.replyable)
    {
        notes.push(quiet(
            "no-reply",
            Role::Status,
            format!(
                "{title} does not support replies from Proofread: there is no way to reply in \
                 this thread from here."
            ),
        ));
    }
    notes
}

fn warning_box(cx: &App) -> Div {
    let look = proofread_theme::look(cx);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .px_2p5()
        .py_2()
        .rounded(cx.theme().radius)
        .bg(look.warning_fill)
}

fn notice_box(parts: Parts<'_>, index: usize, notice: &Notice, cx: &App) -> AnyElement {
    let shown = parts.shown;
    let key = |kind: &str| ElementId::Name(format!("{}/{index}", parts.name(kind)).into());
    let url = shown.thread.root().url().map(str::to_owned);
    warning_box(cx)
        .child(
            div()
                .id(key("notice"))
                .role(Role::Alert)
                .test_support()
                .aria_label(format!("{}. {}", notice.title, notice.why))
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .whitespace_normal()
                .child(
                    div()
                        .font_semibold()
                        .text_color(proofread_theme::look(cx).warning_text)
                        .child(notice.title.clone()),
                )
                .child(notice.why.clone()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .when(notice.needs_account, |buttons| {
                    buttons.child(
                        Button::new(key("notice-connect"))
                            .small()
                            .outline()
                            .label("Connect account…")
                            .accessibility_label(format!("Connect a {} account", shown.provider))
                            .on_click(parts.ask(ThreadAsk::Connect)),
                    )
                })
                .children(url.map(|url| {
                    Button::new(key("notice-open"))
                        .small()
                        .outline()
                        .label(format!("Open on {}", shown.provider))
                        .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&url))
                }))
                .child(
                    Button::new(key("notice-dismiss"))
                        .small()
                        .ghost()
                        .label("Dismiss")
                        .on_click(parts.ask(ThreadAsk::Dismiss(Box::new(notice.about.clone())))),
                ),
        )
        .into_any_element()
}

fn unconfirmed_box(parts: Parts<'_>, unconfirmed: &UnconfirmedReply, cx: &App) -> AnyElement {
    let shown = parts.shown;
    let settle = |name: &'static str, label: String, how: ReplySettle| {
        let (handler, thread) = (parts.handlers.settle.clone(), shown.thread.id().clone());
        Button::new(parts.key(name))
            .small()
            .outline()
            .accessibility_label(label.clone())
            .label(label)
            .on_click(move |_: &ClickEvent, window, cx| handler(&thread, how, window, cx))
    };
    let said = unconfirmed.words(&shown.provider);
    let notice = match unconfirmed.hint() {
        Some(hint) => format!("{said} {hint}"),
        None => said,
    };
    let tooltip = notice.clone();
    warning_box(cx)
        .child(
            div()
                .id(parts.key("unconfirmed"))
                .role(Role::Alert)
                .test_support()
                .aria_label(notice.clone())
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .min_w_0()
                .line_clamp(4)
                .child(notice),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .child(settle(
                    "settle-on",
                    format!("It is on {}", shown.provider),
                    ReplySettle::OnForge,
                ))
                .child(settle(
                    "settle-off",
                    format!("It is not on {}", shown.provider),
                    ReplySettle::NotOnForge,
                ))
                .child(settle(
                    "discard",
                    "Discard".to_owned(),
                    ReplySettle::Discard,
                )),
        )
        .into_any_element()
}

fn reply_area(
    reply: &ReplyView,
    handlers: &Handlers,
    sentinel: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let provider = reply.provider.clone();
    let thread = reply.thread.clone();
    let quiet = |id: &'static str, text: String| {
        div()
            .id(id)
            .role(Role::Label)
            .test_support()
            .aria_label(text.clone())
            .min_w_0()
            .whitespace_normal()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .child(text)
    };
    let content = match &reply.stage {
        ReplyStage::Working(words) => div()
            .id("proofread-reply-working")
            .role(Role::Status)
            .test_support()
            .aria_label(words.clone())
            .text_size(proofread_theme::BODY)
            .text_color(theme.muted_foreground)
            .child(words.clone())
            .into_any_element(),
        ReplyStage::Confirm(confirmation) => {
            let (back, post) = (handlers.back.clone(), handlers.post.clone());
            let (back_thread, post_thread) = (thread.clone(), thread.clone());
            let (key_back_thread, key_post_thread) = (thread.clone(), thread.clone());
            let (key_back, key_post) = (handlers.back.clone(), handlers.post.clone());
            let account = confirmation.account.trim();
            let subject = if reply.subject.is_empty() {
                "this pull request".to_owned()
            } else {
                reply.subject.clone()
            };
            let lead = if account.is_empty() {
                format!("Reply on {subject} · {}", reply.place)
            } else {
                format!("Reply as {account} on {subject} · {}", reply.place)
            };
            let consequence = format!(
                "Nothing has been sent yet. Posting is public to the pull request's \
                 participants. {} posts · {} goes back and keeps your text.",
                key_text(&crate::PostReply, cx).unwrap_or_default(),
                key_text(&crate::BackToReply, cx).unwrap_or_default(),
            );
            let mut spoken = format!(
                "Confirm the reply before it is posted. {lead}. {consequence} Posting to \
                 {provider}: {} Request: {}",
                reply.destination, confirmation.request
            );
            if !account.is_empty() {
                spoken.push_str(&format!(
                    " Posted as {account}, the account connected on this device."
                ));
            }
            let details_open = reply.details_open;
            let resolves = reply.also_resolve == Some(true);
            let toggle = reply.details.clone();
            let details = details_open.then(|| {
                div()
                    .id("proofread-reply-confirm-details-body")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(quiet(
                        "proofread-reply-confirm-account",
                        if account.is_empty() {
                            "Posted as: the account connected on this device".to_owned()
                        } else {
                            format!("Posted as: {account} (the account connected on this device)")
                        },
                    ))
                    .child(quiet(
                        "proofread-reply-confirm-destination",
                        format!("Posting to {provider}: {}", reply.destination),
                    ))
                    .child(quiet(
                        "proofread-reply-confirm-request",
                        confirmation.request.clone(),
                    ))
            });
            div()
                .id("proofread-reply-confirmation")
                .role(Role::Group)
                .test_support()
                .aria_label(spoken)
                .track_focus(&reply.focus)
                .tab_stop(true)
                // A click in what will be posted keeps the keyboard here: the
                // diff around it would take it, and Ctrl+Shift+Enter and Esc
                // belong to this confirmation.
                .on_mouse_down(gpui_kit::MouseButton::Left, {
                    let focus = reply.focus.clone();
                    move |_, window, cx| {
                        focus.focus(window, cx);
                        cx.stop_propagation();
                    }
                })
                .key_context(crate::REPLY_CONFIRM_KEY_CONTEXT)
                .on_action(move |_: &crate::PostReply, window, cx| {
                    key_post(&key_post_thread, window, cx)
                })
                .on_action(move |_: &crate::BackToReply, window, cx| {
                    key_back(&key_back_thread, window, cx)
                })
                .flex()
                .flex_col()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .id("proofread-reply-confirm-lead")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(lead.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(proofread_theme::BODY)
                        .font_medium()
                        .child(lead),
                )
                .child(quiet("proofread-reply-confirm-note", consequence))
                .children(reply.warning.clone().map(|warning| {
                    div()
                        .id("proofread-reply-confirm-unconfirmed")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(warning.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(proofread_theme::BODY)
                        .font_medium()
                        .text_color(theme.warning)
                        .child(warning)
                }))
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child("Exact text of your reply:"),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_h(rems(10.))
                        .overflow_y_scrollbar()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.group_box)
                        .child(
                            div()
                                .id("proofread-reply-confirm-text")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(confirmation.text.clone())
                                .min_w_0()
                                .whitespace_normal()
                                .px_2()
                                .py_1()
                                .child(confirmation.text.clone()),
                        ),
                )
                .children(details)
                .children(reply.also_resolve.map(|ticked| {
                    let (ask, thread) = (handlers.ask.clone(), thread.clone());
                    Checkbox::new("proofread-reply-also-resolve")
                        .small()
                        .label("Also resolve this thread")
                        .checked(ticked)
                        .on_click(move |ticked, window, cx| {
                            ask(&thread, ThreadAsk::AlsoResolve(*ticked), window, cx)
                        })
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                .child(
                    Button::new("proofread-reply-confirm-details")
                        .small()
                        .ghost()
                        .label(if details_open {
                            "Hide request details"
                        } else {
                            "Request details…"
                        })
                        .accessibility_label(if details_open {
                            "Hide the account, the destination and the request this reply will \
                             make"
                        } else {
                            "Show the account, the destination and the request this reply will \
                             make"
                        })
                        .on_click(move |_: &ClickEvent, window, cx| toggle(window, cx)),
                )
                        .child(div().flex_1())
                        .child(
                            Button::new("proofread-reply-back")
                                .small()
                                .ghost()
                                .label("Back to editing")
                                .accessibility_label(
                                    "Go back to editing the reply; nothing is sent",
                                )
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    back(&back_thread, window, cx)
                                }),
                        )
                        .child(
                            Button::new("proofread-reply-post")
                                .small()
                                .primary()
                                .label(if resolves {
                                    "Post reply and resolve"
                                } else {
                                    "Post reply"
                                })
                                .accessibility_label(format!(
                                    "Post this reply{} on {provider}. {}",
                                    if resolves { " and resolve the thread" } else { "" },
                                    key_text(&crate::PostReply, cx).unwrap_or_default()
                                ))
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    post(&post_thread, window, cx)
                                }),
                        ),
                )
                .into_any_element()
        }
        ReplyStage::Writing { problem } => {
            let (review, close, connect) = (
                handlers.review.clone(),
                handlers.close.clone(),
                handlers.connect.clone(),
            );
            let (review_thread, close_thread, connect_thread) =
                (thread.clone(), thread.clone(), thread.clone());
            let ctrl_enter = proofread_keys::save_cap(cx);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x_2()
                        .child(
                            div()
                                .id("proofread-reply-destination")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(format!(
                                    "Reply in this thread on {provider}: {}",
                                    reply.destination
                                ))
                                .tooltip({
                                    let destination = reply.destination.clone();
                                    move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(
                                            destination.clone(),
                                        )
                                        .build(window, cx)
                                    }
                                })
                                .text_size(proofread_theme::BODY)
                                .font_semibold()
                                .child("Reply"),
                        )
                        .child(
                            div()
                                .id("proofread-reply-note")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(format!(
                                    "This reply is posted to {provider} in this thread, where the \
                                     pull request's participants can read it, once you confirm. It \
                                     is not a finding. Until then it is not sent."
                                ))
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(format!("Public on {provider} once you confirm")),
                        ),
                )
                .children(reply.account_problem.as_ref().map(|problem| {
                    let words = format!(
                        "{problem}, so this reply cannot be posted yet. Your words are kept."
                    );
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("proofread-reply-no-account")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(words.clone())
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.warning)
                                .child(words),
                        )
                        .child(
                            Button::new("proofread-reply-connect")
                                .small()
                                .outline()
                                .label("Connect account…")
                                .accessibility_label(format!("Connect a {provider} account"))
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    connect(&connect_thread, window, cx)
                                }),
                        )
                }))
                .child(
                    MarkdownField::new(&reply.input)
                        .accessibility_id("proofread-reply-text")
                        .aria_label("Reply text"),
                )
                .children(problem.clone().map(|problem| {
                    div()
                        .id("proofread-reply-problem")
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
                                .id("proofread-reply-keep")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(format!(
                                    "{} shows what will be posted. {} closes and keeps this text",
                                    proofread_keys::save_text(cx),
                                    proofread_keys::escape_text(cx)
                                ))
                                .flex_1()
                                .min_w_0()
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "Markdown · {} keeps your text",
                                    proofread_keys::escape_text(cx)
                                )),
                        )
                        .child(
                            Button::new("proofread-reply-cancel")
                                .small()
                                .outline()
                                .label("Close")
                                .accessibility_label("Close the field and keep the unsent text")
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    close(&close_thread, window, cx)
                                }),
                        )
                        .child(
                            Button::new("proofread-reply-review")
                                .small()
                                .primary()
                                .label("Review reply…")
                                .accessibility_label(format!(
                                    "Review this reply before posting it on {provider}"
                                ))
                                .when_some(ctrl_enter, |button, key| {
                                    button.child(div().ml_1().child(key))
                                })
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    review(&review_thread, window, cx)
                                }),
                        ),
                )
                .into_any_element()
        }
    };
    let close = handlers.close.clone();
    let closing = reply.thread.clone();
    div()
        .id("proofread-reply-editor")
        .role(Role::Group)
        .test_support()
        .aria_label(format!("Reply in this thread on {provider}"))
        .relative()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        // The text field's Escape reaches here when it has nothing of its own to
        // dismiss.
        .on_action(move |_: &Escape, window: &mut Window, cx: &mut App| close(&closing, window, cx))
        .children(sentinel)
        .child(content)
        .into_any_element()
}
