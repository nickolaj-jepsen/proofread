use super::*;

pub(super) const TITLE_ROW_HEIGHT: Rems = proofread_theme::at_base(32.);
/// Below this width the facts and the reading controls take a second row.
const ONE_ROW_WIDTH: Rems = proofread_theme::at_base(1180.);

impl Proofread {
    pub(super) fn render_review_header(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.files_navigator(cx) {
            return None;
        }
        let mut comparison = None;
        let mut moves = true;
        let (title_id, title, facts) = match self.selected_entry(cx)? {
            SelectedEntry::Branch => {
                let branch = self.review.branch.as_ref()?;
                let (title, facts) = branch::header_identity(branch, cx);
                moves = !branch.pinned_by_id();
                comparison = (!branch.of_uncommitted()).then(|| {
                    branch::comparison_menu(branch, self.revision_check_unsupported_by(cx), cx)
                });
                ("proofread-branch-title", title, facts)
            }
            SelectedEntry::Forge { review, .. } => {
                let (title, facts) = forge_header_identity(&review, cx);
                ("proofread-review-title", title, facts)
            }
            _ => return None,
        };
        let status = self.render_revision_status(cx);
        let reading = (!self.finish_is_open(cx) || self.finish_fits(window))
            .then(|| {
                self.detail
                    .update(cx, |detail, cx| detail.header_controls(cx))
            })
            .flatten()
            .map(|controls| {
                div()
                    .key_context(DETAIL_KEY_CONTEXT)
                    .on_action(cx.listener(|this, _: &FocusFileList, window, cx| {
                        this.focus_file_list(window, cx);
                    }))
                    .child(controls)
            });
        let update = moves.then(|| self.render_update_button(cx)).flatten();
        // The one primary button is filled, and the Kit marks a filled button's
        // focus with a faint line inside it. The keyboard's place must be as
        // plain here as on every other control, so the ring is drawn around it.
        let focus = window
            .use_keyed_state("proofread-finish-review", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let panel_open = self.finish_is_open(cx);
        let composing = self.composer_open() || panel_open;
        let theme = cx.theme();
        let title = div()
            .id(title_id)
            .role(Role::Heading)
            .test_support()
            .aria_label(title.clone())
            .min_w_0()
            .flex_shrink_1()
            .truncate()
            .text_size(proofread_theme::TITLE)
            .font_semibold()
            .text_color(theme.foreground)
            .child(title);
        let finish = div()
            .flex_shrink_0()
            .rounded(theme.radius)
            .border_2()
            .border_color(proofread_theme::focus_outline(focused, theme))
            .child(
                Button::new("proofread-finish-review")
                    .map(|button| {
                        if composing {
                            button.outline()
                        } else {
                            button.primary()
                        }
                    })
                    .selected(panel_open)
                    .aria_selected(panel_open)
                    .focus_ring(false)
                    .track_focus(&focus)
                    .label("Finish review…")
                    .tooltip_with_action(
                        "Choose the findings to send and send them",
                        &crate::SubmitReview,
                        Some(WORKSPACE_KEY_CONTEXT),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.run_command("submit-review", window, cx);
                    })),
            );
        let header = div()
            .id("proofread-review-header")
            .role(Role::Group)
            .test_support()
            .aria_label("Review header")
            .flex_shrink_0()
            .flex()
            .px(proofread_theme::INSET)
            .min_h(proofread_theme::at_base(40.))
            .py_1()
            .overflow_hidden()
            .bg(proofread_theme::look(cx).column)
            .border_b_1()
            .border_color(theme.border);
        let row = |id: &'static str| {
            div()
                .id(id)
                .test_support()
                .flex()
                .items_center()
                .gap_x_3()
                .min_w_0()
        };
        let one_row = window.viewport_size().width >= ONE_ROW_WIDTH.to_pixels(window.rem_size());
        let header = header.flex_col();
        let header = if one_row {
            // Fixed, so a chip appearing in the line moves nothing.
            header.child(
                row("proofread-review-header-title")
                    .h(TITLE_ROW_HEIGHT)
                    .child(title)
                    .children(status)
                    .children(update)
                    .children(facts)
                    .children(comparison)
                    .child(div().flex_1().min_w_0())
                    .children(reading)
                    .child(finish),
            )
        } else {
            header
                .gap_0p5()
                .child(
                    row("proofread-review-header-title")
                        .h(TITLE_ROW_HEIGHT)
                        .child(title)
                        .children(status)
                        .children(update)
                        .children(comparison)
                        .child(div().flex_1().min_w_0())
                        .child(finish),
                )
                .when(!facts.is_empty() || reading.is_some(), |header| {
                    header.child(
                        row("proofread-review-header-state")
                            .flex_wrap()
                            .gap_y_0p5()
                            .overflow_hidden()
                            .children(facts)
                            .child(div().flex_1())
                            .children(reading),
                    )
                })
        };
        Some(header.into_any_element())
    }
}

pub(super) fn forge_review_name(review: &ReviewMetadata) -> String {
    let id = review.id().as_str();
    id.split_once("/review/")
        .map_or(id, |(_, name)| name)
        .to_owned()
}

fn forge_review_number(review: &ReviewMetadata) -> Option<String> {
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

pub(super) fn forge_header_identity(
    review: &ReviewMetadata,
    cx: &mut Context<Proofread>,
) -> (String, Vec<AnyElement>) {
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
    let shown = parts.join(" · ");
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
    (review.title().to_owned(), facts)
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
