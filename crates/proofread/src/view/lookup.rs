//! Where a name is defined or used, over the diff: the list of it, and the
//! file of the one that is chosen beside the list.

use std::time::Duration;

use futures::future::{Either, select};
use gpui_kit::Focusable as _;
use gpui_kit::component::Icon;
use gpui_kit::component::dialog::DialogId;
use proofread_comparison::Side;
use proofread_language::{Answer, Found, Source};
use proofread_preferences::WRAP_LINES;
use proofread_theme::at_base;
use proofread_ui_reader::source_page::{SourceEvent, SourcePage, SourceStanding, SourceText};

use super::code::{Asked, Failed, Programs, Step, To, Work, has_language, looking_up, no_language};
use super::lookup_list::Listing;
use super::settings::framed;
use super::*;
use crate::code::service;
use crate::{
    ExtendSelectionDown, ExtendSelectionUp, GoBack, GoForward, OpenFound, SelectNextLine,
    SelectPreviousLine, ShowDefinition, ShowUses,
};

const WIDTH: Rems = at_base(1180.);
const HEIGHT: Rems = at_base(760.);
const LIST_WIDTH: Rems = at_base(340.);

/// The most of the overlay that the list takes.
const LIST_SHARE: f32 = 0.36;

/// A file that is read sooner takes the place of the one before it at once.
const SOON: Duration = Duration::from_millis(150);

/// What was asked of one name, and the answers so far.
#[derive(Clone)]
pub(super) struct Lookup {
    /// With which of the two lists is in front.
    asked: Asked,
    definitions: Option<Listing>,
    uses: Option<Listing>,
}

impl Lookup {
    pub(super) fn of(asked: Asked, definitions: Option<Listing>) -> Self {
        Self {
            asked,
            definitions,
            uses: None,
        }
    }

    pub(super) fn asked(&self) -> &Asked {
        &self.asked
    }

    /// The list in front, once anything is known of it.
    pub(super) fn listing(&self) -> Option<&Listing> {
        if self.asked.uses {
            self.uses.as_ref()
        } else {
            self.definitions.as_ref()
        }
    }

    pub(super) fn listing_mut(&mut self) -> &mut Option<Listing> {
        if self.asked.uses {
            &mut self.uses
        } else {
            &mut self.definitions
        }
    }

    /// A list that was missing for want of a program is asked for again when
    /// others are chosen.
    fn use_programs(&mut self, programs: Programs) {
        if self.asked.programs == programs {
            return;
        }
        self.asked.programs = programs;
        for listing in [&mut self.definitions, &mut self.uses] {
            if listing.as_ref().is_some_and(Listing::lacks_a_server) {
                *listing = None;
            }
        }
    }

    /// Without what was still being asked: that is asked again.
    pub(super) fn at_rest(&self) -> Self {
        let done = |listing: &Option<Listing>| listing.clone().filter(|it| !it.is_working());
        Self {
            asked: self.asked.clone(),
            definitions: done(&self.definitions),
            uses: done(&self.uses),
        }
    }
}

/// A line of a file on one side of the review, or of a dependency's file that
/// an answer about that side named.
#[derive(Clone, Debug, PartialEq, Eq)]
struct At {
    side: Side,
    source: Source,
    line: usize,
}

impl At {
    fn is_same_file(&self, other: &Self) -> bool {
        self.side == other.side && self.source == other.source
    }
}

/// The way back from the overlay, and what closing it forgets.
#[derive(Clone, Copy)]
struct Origin {
    /// How many places could be gone back to when it opened.
    depth: usize,
    /// The last of those is the line it is over.
    is_over_last: bool,
}

/// What the settings took the place of.
pub(super) struct Aside {
    lookup: Lookup,
    origin: Origin,
}

pub(super) struct Overlay {
    dialog: DialogId,
    lookup: Lookup,
    work: Option<Work>,
    page: Entity<SourcePage>,
    _heard: Subscription,
    /// What the page is to show, and what it shows.
    wanted: Option<At>,
    shown: Option<At>,
    read: Option<Work>,
    origin: Origin,
    pub(super) list_focus: FocusHandle,
}

impl Proofread {
    pub(super) fn lookup(&self) -> Option<&Lookup> {
        self.code.overlay.as_ref().map(|open| &open.lookup)
    }

    pub(super) fn lookup_mut(&mut self) -> Option<&mut Lookup> {
        self.code.overlay.as_mut().map(|open| &mut open.lookup)
    }

    /// Something new was asked, from the diff or from the file in the overlay.
    pub(super) fn look_up(&mut self, lookup: Lookup, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place_now(cx);
        self.code.trail.leave(here);
        self.show_lookup(lookup, window, cx);
    }

    pub(super) fn show_lookup(
        &mut self,
        lookup: Lookup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quiet_code_note(cx);
        if self.code.card.is_some() && self.code.overlay.is_none() {
            // The card has the keyboard, and is no longer there to get it back.
            self.detail
                .update(cx, |detail, cx| detail.focus_diff(window, cx));
        }
        self.close_card(cx);
        self.close_narrow_list(window, cx);
        let depth = self.code.trail.depth();
        match &mut self.code.overlay {
            Some(open) => {
                open.lookup = lookup;
                if depth < open.origin.depth {
                    open.origin = Origin {
                        depth,
                        is_over_last: false,
                    };
                }
            }
            None => {
                let here = self.place_now(cx);
                let origin = Origin {
                    depth,
                    is_over_last: self.code.trail.ends_at(here.as_ref()),
                };
                self.open_overlay(lookup, origin, window, cx);
            }
        }
        if let Some(open) = &self.code.overlay {
            open.list_focus.focus(window, cx);
        }
        self.fill_lookup(cx);
    }

    fn open_overlay(
        &mut self,
        lookup: Lookup,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.new(|cx| SourcePage::new(window, cx));
        let wrap = self.preferences.read(cx).get(&WRAP_LINES);
        page.update(cx, |page, cx| page.set_wrap(wrap, cx));
        let heard = cx.subscribe_in(&page, window, |this, _, event, window, cx| match event {
            SourceEvent::Name(ask) => this.on_name(ask, true, window, cx),
            SourceEvent::Leave => this.leave_lookup(window, cx),
            SourceEvent::ShowInDiff => this.show_in_diff(window, cx),
            SourceEvent::Retry => {
                if let Some(open) = &mut this.code.overlay {
                    open.wanted = None;
                }
                this.show_chosen(cx);
            }
        });
        let (this, id) = (cx.entity(), page.entity_id());
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let closed = this.clone();
            this.update(cx, |this, cx| this.render_lookup(dialog, window, cx))
                // An Enter that nothing in it takes is not a wish to close it.
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    closed.update(cx, |this, cx| this.lookup_closed(id, cx));
                })
        });
        self.code.overlay = Some(Overlay {
            dialog,
            lookup,
            work: None,
            page,
            _heard: heard,
            wanted: None,
            shown: None,
            read: None,
            origin,
            list_focus: cx.focus_handle().tab_stop(true),
        });
        cx.notify();
    }

    /// The way back stays as it is.
    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.code.overlay.take() {
            window.close_dialog_by_id(open.dialog, cx);
            self.close_card(cx);
            cx.notify();
        }
    }

    /// The reviewer is done with it, and is where it was opened from.
    pub(super) fn leave_lookup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.code.overlay {
            let (dialog, page) = (open.dialog, open.page.entity_id());
            window.close_dialog_by_id(dialog, cx);
            self.lookup_closed(page, cx);
        }
        if let Some(aside) = self.code.aside.take() {
            self.forget_since(aside.origin);
        }
    }

    fn forget_since(&mut self, origin: Origin) {
        let depth = origin.depth - usize::from(origin.is_over_last);
        self.code.trail.cut(depth);
    }

    fn lookup_closed(&mut self, page: gpui_kit::EntityId, cx: &mut Context<Self>) {
        let closed = self
            .code
            .overlay
            .take_if(|open| open.page.entity_id() == page);
        if let Some(open) = closed {
            self.forget_since(open.origin);
            self.close_card(cx);
            self.quiet_code_note(cx);
            cx.notify();
        }
    }

    /// The settings open in its place, and it comes back once they are closed.
    pub(super) fn put_lookup_aside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.code.overlay {
            self.code.aside = Some(Aside {
                lookup: open.lookup.at_rest(),
                origin: open.origin,
            });
            self.close_overlay(window, cx);
        }
    }

    pub(super) fn take_lookup_back(
        &mut self,
        aside: Aside,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_still_asked_here(&aside.lookup.asked, cx) {
            return;
        }
        self.show_lookup(aside.lookup, window, cx);
        if let Some(open) = &mut self.code.overlay {
            open.origin = aside.origin;
        }
    }

    pub(super) fn show_kind(&mut self, uses: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.code.overlay else {
            return;
        };
        open.list_focus.focus(window, cx);
        if open.lookup.asked.uses != uses {
            open.lookup = open.lookup.at_rest();
            open.lookup.asked.uses = uses;
            self.close_card(cx);
            self.fill_lookup(cx);
        }
    }

    pub(super) fn look_up_again(&mut self, cx: &mut Context<Self>) {
        if let Some(lookup) = self.lookup_mut() {
            *lookup.listing_mut() = None;
            self.fill_lookup(cx);
        }
    }

    /// Asks for the list in front unless it is there.
    fn fill_lookup(&mut self, cx: &mut Context<Self>) {
        let programs = self.chosen_programs(cx);
        let Some(open) = &mut self.code.overlay else {
            return;
        };
        open.lookup.use_programs(programs);
        open.work = None;
        if open.lookup.listing().is_none()
            && let Some(service) = service(cx)
        {
            let asked = open.lookup.asked.clone();
            *open.lookup.listing_mut() = Some(Listing::working(looking_up(&asked)));
            let work = self.work_on(&asked, To::Lookup, service, cx);
            if let Some(open) = &mut self.code.overlay {
                open.work = Some(work);
            }
        }
        self.show_chosen(cx);
        cx.notify();
    }

    pub(super) fn take_lookup_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some(lookup) = self.lookup() else {
            return;
        };
        let (uses, side) = (lookup.asked.uses, lookup.asked.side());
        let listing = match step {
            Step::Working(words) => Listing::working(words),
            Step::Failed(failed) => Listing::failed(failed),
            Step::Done(
                Answer::Uses {
                    uses: found,
                    left_out,
                },
                notes,
            ) if uses => self.list_found(found, side, left_out, notes, cx),
            Step::Done(Answer::Definitions(found), notes) if !uses => {
                let found = found.into_iter().map(|it| it.found).collect();
                self.list_found(found, side, 0, notes, cx)
            }
            Step::Done(..) => Listing::failed(Failed::not_an_answer()),
            Step::NotAllowed => Listing::failed(Failed::taken_back()),
        };
        if let Some(lookup) = self.lookup_mut() {
            *lookup.listing_mut() = Some(listing);
        }
        self.show_chosen(cx);
        cx.notify();
    }

    /// The path that the review has for its file, when the line is in the diff.
    fn in_diff(&self, at: &At, cx: &App) -> Option<String> {
        let Source::Tree(path) = &at.source else {
            return None;
        };
        let path = self.changed_file(at.side, path, cx)?;
        let detail = self.detail.read(cx);
        detail.has_line(&path, at.side, at.line).then_some(path)
    }

    pub(super) fn show_in_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.code.overlay.as_ref().and_then(|it| it.wanted.clone());
        let Some((path, at)) = wanted.and_then(|at| Some((self.in_diff(&at, cx)?, at))) else {
            return;
        };
        let here = self.place_now(cx);
        if self.go_to_line(&path, at.side, at.line, window, cx) {
            self.code.trail.leave(here);
        }
    }

    /// Goes to the chosen line in the diff, or to its file beside the list
    /// where the diff does not have it.
    pub(super) fn open_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.code.overlay else {
            return;
        };
        let Some(wanted) = &open.wanted else {
            return;
        };
        if self.in_diff(wanted, cx).is_some() {
            self.show_in_diff(window, cx);
        } else {
            open.page.focus_handle(cx).focus(window, cx);
        }
    }

    /// Brings the page to the line that was chosen last in the list.
    pub(super) fn show_chosen(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.code.overlay else {
            return;
        };
        let Some(listing) = open.lookup.listing() else {
            return;
        };
        let Some(Found { source, line, .. }) = listing.found_to_read().cloned() else {
            if listing.has_nothing() {
                (open.wanted, open.shown, open.read) = (None, None, None);
                open.page.update(cx, SourcePage::clear);
            }
            return;
        };
        let side = open.lookup.asked.side();
        let at = At { side, source, line };
        if open.wanted.as_ref() == Some(&at) {
            return;
        }
        open.wanted = Some(at.clone());
        open.read = None;
        let page = open.page.clone();
        let is_held = { open.shown.as_ref() }.is_some_and(|shown| shown.is_same_file(&at));
        let held = page.read(cx).source().filter(|_| is_held).cloned();
        self.close_card(cx);
        match held {
            Some(held) => self.take_text(at, SourceText { line, ..held }, cx),
            None => self.read_file(at, cx),
        }
    }

    fn read_file(&mut self, at: At, cx: &mut Context<Self>) {
        let Some(service) = service(cx) else {
            return;
        };
        let (path, standing) = match &at.source {
            Source::Tree(path) => (
                self.shown_path(path),
                match self.changed_file(at.side, path, cx) {
                    Some(_) => SourceStanding::Changed,
                    None => SourceStanding::Unchanged,
                },
            ),
            Source::Outside { label, .. } => (label.clone(), SourceStanding::Outside),
        };
        let Some(open) = &mut self.code.overlay else {
            return;
        };
        let ground = open.lookup.asked.ground.clone();
        let (page, line) = (open.page.downgrade(), at.line);
        open.read = Some(Work::begin(cx, async move |this, cx, stopped| {
            let source = at.source.clone();
            let reading = cx.background_spawn(async move {
                match &source {
                    Source::Outside { .. } => ground
                        .host()
                        .read_outside(&service.languages, &source)
                        .map_err(|problem| problem.message().to_owned()),
                    Source::Tree(path) => {
                        let held = match ground.look()? {
                            Some(held) => held,
                            None => ground.fetch(&service, &stopped)?,
                        };
                        held.host
                            .read_tree_file(&held.path, &held.tree, path)
                            .map_err(|problem| problem.message().to_owned())
                    }
                }
            });
            let soon = cx.background_executor().timer(SOON);
            let text = match select(reading, soon).await {
                Either::Left((text, _)) => text,
                Either::Right(((), reading)) => {
                    this.update(cx, |this, _| {
                        if let Some(open) = &mut this.code.overlay {
                            open.shown = None;
                        }
                    })
                    .ok();
                    page.update(cx, |page, cx| page.show_loading(path.clone(), cx))
                        .ok();
                    reading.await
                }
            };
            this.update(cx, |this, cx| match text {
                Ok(text) => {
                    let text = SourceText {
                        path,
                        text: text.into(),
                        line,
                        standing,
                    };
                    this.take_text(at, text, cx);
                }
                Err(problem) => {
                    if let Some(open) = &mut this.code.overlay {
                        open.shown = None;
                    }
                    page.update(cx, |page, cx| {
                        page.show_loading(path, cx);
                        page.show_problem(problem, cx);
                    })
                    .ok();
                }
            })
            .ok();
        }));
    }

    fn take_text(&mut self, at: At, text: SourceText, cx: &mut Context<Self>) {
        let Some(open) = &mut self.code.overlay else {
            return;
        };
        let names: Option<fn(&str) -> bool> = match &at.source {
            Source::Outside { .. } => None,
            Source::Tree(_) => Some(has_language),
        };
        open.shown = Some(at);
        open.page.update(cx, |page, cx| {
            page.set_names(names, cx);
            page.show(text, cx);
        });
    }

    /// The side and the path in the tree of the file on the page, whose names
    /// can be asked about.
    pub(super) fn file_on_page(&self) -> Option<(Side, String)> {
        let shown = self.code.overlay.as_ref()?.shown.as_ref()?;
        match &shown.source {
            Source::Tree(path) => Some((shown.side, path.clone())),
            Source::Outside { .. } => None,
        }
    }

    pub(super) fn page(&self) -> Option<&Entity<SourcePage>> {
        self.code.overlay.as_ref().map(|open| &open.page)
    }

    /// A key that no name in the page has answered.
    fn show_kind_or_say_why(&mut self, uses: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.code.overlay else {
            return;
        };
        if !open.page.focus_handle(cx).contains_focused(window, cx) {
            return self.show_kind(uses, window, cx);
        }
        let why = match open.shown.as_ref().map(|shown| &shown.source) {
            Some(Source::Outside { .. }) => {
                "Names in a file outside the repository can't be looked up.".to_owned()
            }
            Some(Source::Tree(path)) => {
                no_language(path).unwrap_or_else(|| super::code::NO_NAME.to_owned())
            }
            None => super::code::NO_NAME.to_owned(),
        };
        self.say_of_code(why, cx);
    }

    fn move_line_on_page(
        &mut self,
        delta: isize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.page().cloned() {
            page.update(cx, |page, cx| {
                page.move_selected_line(delta, extend, window, cx);
            });
        }
    }

    fn render_lookup(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let Some(open) = &self.code.overlay else {
            return dialog;
        };
        let has_line = open
            .wanted
            .as_ref()
            .is_some_and(|at| self.in_diff(at, cx).is_some());
        let listing = open.lookup.listing();
        let has_key =
            listing.is_some_and(Listing::has_line_chosen) && open.list_focus.is_focused(window);
        let key: Option<&'static dyn gpui_kit::Action> = has_key.then_some(&OpenFound);
        open.page
            .update(cx, |page, cx| page.set_to_diff(has_line, key, cx));
        let page = open.page.clone();
        let title = self.lookup_title(open, cx);
        let (dialog, body, width) = framed(dialog, size(WIDTH, HEIGHT), window, cx);
        let list = LIST_WIDTH
            .to_pixels(window.rem_size())
            .min(width * LIST_SHARE);
        dialog.title(title).child(
            body.id("proofread-lookup")
                .test_support()
                .key_context(crate::LOOKUP_KEY_CONTEXT)
                .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
                .on_action(cx.listener(|this, _: &GoForward, window, cx| {
                    this.go_forward(window, cx);
                }))
                .on_action(cx.listener(|this, _: &ShowDefinition, window, cx| {
                    this.show_kind_or_say_why(false, window, cx);
                }))
                .on_action(cx.listener(|this, _: &ShowUses, window, cx| {
                    this.show_kind_or_say_why(true, window, cx);
                }))
                .on_action(cx.listener(|this, _: &SelectPreviousLine, window, cx| {
                    this.move_line_on_page(-1, false, window, cx);
                }))
                .on_action(cx.listener(|this, _: &SelectNextLine, window, cx| {
                    this.move_line_on_page(1, false, window, cx);
                }))
                .on_action(cx.listener(|this, _: &ExtendSelectionUp, window, cx| {
                    this.move_line_on_page(-1, true, window, cx);
                }))
                .on_action(cx.listener(|this, _: &ExtendSelectionDown, window, cx| {
                    this.move_line_on_page(1, true, window, cx);
                }))
                .flex()
                .flex_col()
                .min_h_0()
                .children(self.render_code_note(cx))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_shrink_0()
                                .w(list)
                                .min_h_0()
                                .bg(proofread_theme::look(cx).column)
                                .border_r_1()
                                .border_color(cx.theme().border)
                                .child(self.lookup_column(window, cx)),
                        )
                        .child(div().flex_1().min_w_0().min_h_0().child(page)),
                ),
        )
    }

    fn lookup_title(&self, open: &Overlay, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let asked = &open.lookup.asked;
        let name = asked.pick.name.clone();
        let mut revision = asked.ground.at_words();
        if asked.side() == Side::Original {
            revision.push_str(", before the change");
        }
        let what = if asked.uses { "Uses" } else { "Definitions" };
        let theme = cx.theme();
        div()
            .flex()
            .items_center()
            .gap_2()
            .h_5()
            .min_w_0()
            // The close button is over the end of it.
            .pr_8()
            .when(self.code.trail.depth() > open.origin.depth, |title| {
                title.child(
                    Button::new("proofread-lookup-back")
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::ChevronLeft))
                        .label("Back")
                        .accessibility_label("Back to what was looked up before")
                        .when_some(proofread_keys::key_cap(&GoBack, cx), |button, key| {
                            button.child(div().ml_1().child(key))
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.go_back(window, cx);
                        })),
                )
            })
            .child(
                div()
                    .id("proofread-lookup-name")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(format!("{what} of {name} {revision}"))
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .child(name),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_normal()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(revision),
            )
    }
}
