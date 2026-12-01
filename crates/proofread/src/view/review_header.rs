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
        let composing = self.composer_open() || self.finish_is_open();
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
            .text_base()
            .font_semibold()
            .text_color(theme.foreground)
            .child(title);
        let finish = div()
            .flex_shrink_0()
            .rounded(theme.radius)
            .border_2()
            .border_color(if focused {
                theme.ring
            } else {
                gpui_kit::transparent_black()
            })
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
            .px_3()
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
                            .items_center()
                            .gap_3()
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
