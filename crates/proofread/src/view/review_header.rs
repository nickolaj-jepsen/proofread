//! The review's header: one row between the title bar and the regions.
//!
//! It says what is being reviewed (the title, the pull request's number, the
//! target and feature branch, the revisions the review is pinned to) and carries
//! what the whole review is asked to do: a newer revision announced as a chip
//! beside **Update review…**, and **Finish review…**, the one primary button on
//! the screen while no finding is being written. Anything else a review has to
//! say sits in the chip, in the list column's footer or at the file it concerns,
//! never in a strip above the diff, so the diff starts directly under this row
//! and the bar that belongs to it.

use super::*;

impl Proofread {
    /// The header of the review on screen, or nothing when the window shows no
    /// single review.
    pub(super) fn render_review_header(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.files_navigator(cx) {
            return None;
        }
        let (title_id, title, facts) = match self.selected_entry(cx)? {
            SelectedEntry::Branch => {
                let branch = self.review.branch.as_ref()?;
                let (title, facts) = branch::header_identity(branch, cx);
                ("proofread-branch-title", title, facts)
            }
            SelectedEntry::Forge { review, .. } => {
                let (title, facts) = forge_header_identity(&review, cx);
                ("proofread-review-title", title, facts)
            }
            _ => return None,
        };
        let status = self.render_revision_status(cx);
        let update = self.render_update_button(cx);
        // The one primary button is filled, and the Kit marks a filled button's
        // focus with a faint line inside it. The keyboard's place must be as
        // plain here as on every other control, so the ring is drawn around it.
        let focus = window
            .use_keyed_state("proofread-finish-review", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        // While the Finish review panel is open its Send button is the screen's
        // one primary, as a composer's save button is.
        let composing = self.composer_open() || self.finish_is_open(cx);
        let narrow = self.narrow_review(window, cx);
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
                // While a composer or the panel is open, its button is the
                // screen's one primary.
                Button::new("proofread-finish-review")
                    .small()
                    .map(|button| {
                        if composing {
                            button.outline()
                        } else {
                            button.primary()
                        }
                    })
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
            .px(rems(10. / 12.))
            .min_h(rems(40. / 12.))
            .py_1()
            .overflow_hidden()
            .border_b_1()
            .border_color(theme.border);
        if narrow {
            // Two rows, so that nothing is cut off or drawn over another control:
            // what the review is and the one primary button, then where it stands.
            return Some(
                header
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("proofread-review-header-title")
                            .test_support()
                            .flex()
                            .items_center()
                            .gap_3()
                            .min_w_0()
                            .child(title)
                            .child(div().flex_1().min_w_0())
                            .child(finish),
                    )
                    .child(
                        div()
                            .id("proofread-review-header-state")
                            .test_support()
                            .flex()
                            // Wrapping, so the update chip is given its words
                            // on a line of its own, not a stub of them.
                            .flex_wrap()
                            .items_center()
                            .gap_x_3()
                            .gap_y_1()
                            .min_w_0()
                            .overflow_hidden()
                            .children(facts)
                            .children(status)
                            .child(update),
                    )
                    .into_any_element(),
            );
        }
        Some(
            header
                .items_center()
                .gap_3()
                .child(title)
                .children(facts)
                .children(status)
                .child(update)
                .child(div().flex_1().min_w_0())
                .child(finish)
                .into_any_element(),
        )
    }
}

/// A branch or revision name as the boards draw a ref: a bordered mono chip.
pub(crate) fn ref_chip(name: &str, theme: &gpui_kit::component::Theme) -> gpui_kit::Div {
    div()
        .max_w(rems(12.))
        .truncate()
        .px(rems(7. / 12.))
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .font_family(theme.mono_font_family.clone())
        .text_color(theme.foreground)
        .child(name.to_owned())
}

/// How a forge review is named to a person: the repository and number the
/// provider's id ends in ("octo/proofread#214"), without the plumbing before it.
pub(super) fn forge_review_name(review: &ReviewMetadata) -> String {
    let id = review.id().as_str();
    id.split_once("/review/")
        .map_or(id, |(_, name)| name)
        .to_owned()
}

/// The review's number as a forge writes it ("#214"), when its id carries one.
fn forge_review_number(review: &ReviewMetadata) -> Option<String> {
    let id = review.id().as_str();
    id.rsplit_once('#')
        .filter(|(_, number)| !number.is_empty())
        .map(|(_, number)| format!("#{number}"))
}

/// The revision the review was read at under `role` (its base, its head).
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

/// What the review header says of a pull request, from the review's own fields:
/// its title, its number, the feature branch into the target branch, and the
/// pinned head as a short id. The provider's context line and every revision
/// with its whole id are in the list column's Commits view, not in this row.
pub(super) fn forge_header_identity(
    review: &ReviewMetadata,
    cx: &mut Context<Proofread>,
) -> (String, Vec<AnyElement>) {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let mut facts = Vec::new();
    if let Some(number) = forge_review_number(review) {
        facts.push(
            div()
                .id("proofread-review-number")
                .role(Role::Label)
                .test_support()
                .flex_shrink_0()
                .aria_label(number.clone())
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child(number)
                .into_any_element(),
        );
    }
    let target = pinned(review, "Base");
    let feature = pinned(review, "Head");
    if let (Some(feature), Some(target)) = (feature, target) {
        let chip = |name: &str| ref_chip(name, theme);
        let text = format!("{} into {}", feature.name(), target.name());
        facts.push(
            div()
                .id("proofread-review-branches")
                .role(Role::Label)
                .test_support()
                .aria_label(text)
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child(chip(feature.name()))
                .child("into")
                .child(chip(target.name()))
                .into_any_element(),
        );
    }
    if let Some(head) = feature {
        let full = head.id().to_owned();
        facts.push(
            div()
                .id("proofread-review-pinned-head")
                .role(Role::Label)
                .test_support()
                .flex_shrink_0()
                .aria_label(format!("at {}", head.short_id()))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(format!("Pinned head {full}"))
                        .build(window, cx)
                })
                .flex()
                .gap_1()
                .text_size(proofread_theme::SMALL)
                .text_color(muted)
                .child("at")
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .child(head.short_id()),
                )
                .into_any_element(),
        );
    }
    (review.title().to_owned(), facts)
}

/// What the header leaves out of a pull request, in the Commits view: the
/// provider's context line and each revision with its whole id, to read or copy.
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
        .px_3()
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
            Button::new("proofread-review-copy-ids")
                .xsmall()
                .ghost()
                .label("Copy ids")
                .accessibility_label("Copy the full revision ids")
                .tooltip("Copy every revision with its whole id")
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(all.clone()));
                })),
        )
        .into_any_element()
}
