use proofread_ui_reader::detail::HeaderRoom;

use super::*;

pub(super) const TITLE_ROW_HEIGHT: Rems = proofread_theme::at_base(32.);
const ROW_HEIGHT: Rems = proofread_theme::at_base(40.);
/// The width beside the tabs, given out in the order things matter. What does
/// not fit is left out whole, so nothing in the row is ever cut or wrapped.
struct Room(f32);

impl Room {
    fn new(beside: gpui_kit::Pixels, rem: gpui_kit::Pixels) -> Self {
        Self(beside.as_f32() / rem.as_f32() * proofread_theme::BASE_FONT_SIZE)
    }

    /// Takes the width, in pixels at the base font, whether it is there or not.
    fn needs(&mut self, width: f32) {
        self.0 -= width;
    }

    fn takes(&mut self, width: f32) -> bool {
        let fits = self.0 >= width;
        if fits {
            self.0 -= width;
        }
        fits
    }
}

impl Proofread {
    /// The one row under the title bar is drawn as soon as there is something
    /// to list.
    pub(super) fn has_row(&self) -> bool {
        self.active.is_some()
    }

    /// The list column's tabs over the list column, then what is done with the
    /// comparison beside it.
    pub(super) fn render_row(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.has_row() {
            return None;
        }
        let regions = self.regions(window, cx);
        let narrow = self.lists_open_over_the_diff(window, cx);
        let in_review = self.files_navigator(cx);
        let moves = !self
            .review
            .branch
            .as_ref()
            .is_some_and(|branch| branch.pinned_by_id());
        let update = (in_review && moves)
            .then(|| self.render_update_button(cx))
            .flatten();
        let status = in_review.then(|| self.render_revision_status(cx)).flatten();
        let beside = window.viewport_size().width
            - regions.sidebar
            - if regions.list_shown {
                regions.list
            } else {
                gpui_kit::Pixels::ZERO
            };
        let main = self.main_button(cx);
        let mut left = Room::new(beside, window.rem_size());
        // The ends of the row.
        left.needs(24.);
        if narrow {
            left.needs(self.tabs_width(cx) + 24.);
        }
        if in_review {
            // `+ Finding` without its word.
            left.needs(48.);
        }
        if let Some(button) = &main {
            left.needs(button.width() + 12.);
        }
        let view = left.takes(76.) || !narrow;
        if !narrow {
            left.needs(self.detail.read(cx).tools_offered() as f32 * 72.);
            if update.is_some() {
                left.needs(132.);
            }
            if status.is_some() {
                left.needs(132.);
            }
        }
        let room = HeaderRoom {
            view,
            tools: !narrow,
            labels: !in_review || (!narrow && left.takes(72.)),
            position: left.takes(88.),
            totals: left.takes(88.),
        };
        // They shorten to what is left of them, and say the rest to a screen
        // reader.
        let facts_fit = !narrow && left.takes(96.);
        let items = narrow.then(|| self.narrow_items(view, cx));
        let lists = (regions.list_shown || narrow).then(|| self.render_list_tabs(items, cx));
        // Beside the tabs they would be cut to nothing.
        let (under, status, update) = if narrow {
            (status.into_iter().chain(update).collect(), None, None)
        } else {
            (Vec::new(), status, update)
        };
        let reading = (!self.finish_is_open(cx) || self.finish_fits(window))
            .then(|| {
                self.detail
                    .update(cx, |detail, cx| detail.header_controls(room, cx))
            })
            .flatten()
            .map(|controls| {
                div()
                    .flex_shrink_0()
                    .key_context(DETAIL_KEY_CONTEXT)
                    .on_action(cx.listener(|this, _: &FocusFileList, window, cx| {
                        this.focus_file_list(window, cx);
                    }))
                    .child(controls)
            });
        let review = in_review
            .then(|| self.review_in_the_row(facts_fit, status, update, cx))
            .flatten();
        let main = main.map(|button| self.render_main_button(button, window, cx));
        let (id, name) = match &review {
            Some(review) => ("proofread-review-header", review.name.clone()),
            None => ("proofread-commit-header", "Commit header".to_owned()),
        };
        let theme = cx.theme();
        let hairline = theme.border;
        let row = div()
            .id(id)
            .role(Role::Group)
            .test_support()
            .aria_label(name)
            .flex_shrink_0()
            .flex()
            .h(ROW_HEIGHT)
            .bg(proofread_theme::look(cx).column)
            .border_b_1()
            .border_color(hairline)
            .when(regions.sidebar > gpui_kit::Pixels::ZERO, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .w(regions.sidebar)
                        .border_r_1()
                        .border_color(hairline),
                )
            })
            .children(lists.map(|tabs| {
                div()
                    .id("proofread-row-lists")
                    .test_support()
                    .flex()
                    .px(proofread_theme::INSET)
                    .map(|lists| {
                        if narrow {
                            lists.min_w_0()
                        } else {
                            lists
                                .flex_shrink_0()
                                .w(regions.list)
                                .border_r_1()
                                .border_color(hairline)
                        }
                    })
                    .child(tabs)
            }))
            .child(
                div()
                    .id("proofread-row-reading")
                    .test_support()
                    .flex()
                    .map(|reading| {
                        if narrow {
                            // The tabs give way, never the main button.
                            reading.flex_grow(1.).flex_shrink_0()
                        } else {
                            reading.flex_1()
                        }
                    })
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .px(proofread_theme::INSET)
                    .overflow_hidden()
                    .children(review.map(|review| review.said))
                    .child(div().flex_1().min_w_0())
                    .children(reading)
                    .children(main),
            );
        let notices = (!under.is_empty()).then(|| {
            div()
                .id("proofread-row-notices")
                .test_support()
                .flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .px(proofread_theme::INSET)
                .py_1()
                .bg(proofread_theme::look(cx).column)
                .border_b_1()
                .border_color(hairline)
                .children(under)
        });
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(row)
                .children(notices)
                .into_any_element(),
        )
    }

    fn review_in_the_row(
        &self,
        facts_fit: bool,
        status: Option<AnyElement>,
        update: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<ReviewInTheRow> {
        let mut name = "Review header".to_owned();
        let facts = match self.selected_entry(cx)? {
            SelectedEntry::Branch => {
                let branch = self.review.branch.as_ref()?;
                if !branch.of_uncommitted() {
                    name = format!("Comparison: {}", branch::pinned_sides(branch));
                }
                branch::header_facts(branch, cx)
            }
            SelectedEntry::Forge { review, .. } => forge_header_facts(&review, cx),
            _ => return None,
        };
        let said = div()
            .flex()
            .items_center()
            .gap_3()
            .min_w_0()
            .children(status)
            .children(update)
            .when(facts_fit, |said| said.children(facts));
        Some(ReviewInTheRow {
            name,
            said: said.into_any_element(),
        })
    }
}

struct ReviewInTheRow {
    name: String,
    said: AnyElement,
}

pub(super) fn forge_review_name(review: &ReviewMetadata) -> String {
    let id = review.id().as_str();
    id.split_once("/review/")
        .map_or(id, |(_, name)| name)
        .to_owned()
}

pub(super) fn forge_review_number(review: &ReviewMetadata) -> Option<String> {
    let id = review.id().as_str();
    id.rsplit_once('#')
        .filter(|(_, number)| !number.is_empty())
        .map(|(_, number)| format!("#{number}"))
}

fn pinned<'a>(
    review: &'a ReviewMetadata,
    role: &str,
) -> Option<&'a proofread_comparison::PinnedRevision> {
    review
        .revisions()
        .iter()
        .find(|revision| revision.role() == role)
        .map(|revision| revision.revision())
}

pub(super) fn forge_header_facts(
    review: &ReviewMetadata,
    cx: &mut Context<Proofread>,
) -> Vec<AnyElement> {
    let muted = cx.theme().muted_foreground;
    let mut parts = Vec::new();
    if let Some(number) = forge_review_number(review) {
        parts.push(number);
    }
    let target = pinned(review, "Base");
    let feature = pinned(review, "Head");
    if let (Some(feature), Some(target)) = (feature, target) {
        parts.push(format!("{} into {}", feature.name(), target.name()));
    }
    let full = feature.map(|head| head.id().to_owned());
    // The path above says the number already.
    let shown = parts.last().cloned().unwrap_or_default();
    if let Some(head) = feature {
        parts.push(format!("at {}", head.short_id()));
    }
    let mut facts = Vec::new();
    if !shown.is_empty() {
        let line = parts.join(" · ");
        facts.push(
            div()
                .id("proofread-review-detail")
                .role(Role::Label)
                .test_support()
                .min_w_0()
                .flex_shrink_1()
                .truncate()
                .aria_label(line.clone())
                .when_some(full, |this, full| {
                    this.tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(format!("Pinned head {full}"))
                            .build(window, cx)
                    })
                })
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child(shown)
                .into_any_element(),
        );
    }
    facts
}

pub(super) fn forge_review_details(
    review: &ReviewMetadata,
    cx: &mut Context<Proofread>,
) -> AnyElement {
    let theme = cx.theme();
    let line = |id: String, full: String, shown: String| {
        div()
            .id(id)
            .role(Role::Label)
            .test_support()
            .aria_label(full)
            .min_w_0()
            .whitespace_normal()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .child(shown)
    };
    let all = review
        .revisions()
        .iter()
        .map(|revision| {
            format!(
                "{} {} · {}",
                revision.role(),
                revision.revision().name(),
                revision.revision().id()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    div()
        .id("proofread-review-details")
        .role(Role::Group)
        .test_support()
        .aria_label("Review facts")
        .flex()
        .flex_col()
        .gap_1()
        .px(proofread_theme::INSET)
        .py_2()
        .border_b_1()
        .border_color(theme.border)
        .child(line(
            "proofread-review-id".to_owned(),
            review.id().as_str().to_owned(),
            review.id().as_str().to_owned(),
        ))
        .child(line(
            "proofread-review-context".to_owned(),
            review.context().to_owned(),
            review.context().to_owned(),
        ))
        .child(
            div()
                .id("proofread-review-revisions")
                .role(Role::Group)
                .test_support()
                .aria_label("Revisions")
                .flex()
                .flex_col()
                .gap_0p5()
                .children(review.revisions().iter().map(|revision| {
                    let slug = revision.role().to_ascii_lowercase().replace(' ', "-");
                    let full = format!(
                        "{} {} · {}",
                        revision.role(),
                        revision.revision().name(),
                        revision.revision().id()
                    );
                    line(
                        format!("proofread-review-revision/{slug}"),
                        full.clone(),
                        full,
                    )
                })),
        )
        .child(
            Clipboard::new("proofread-review-copy-ids")
                .small()
                .label("Copy ids")
                .accessibility_label("Copy the full revision ids")
                .tooltip("Copy every revision with its whole id")
                .value(all),
        )
        .into_any_element()
}
