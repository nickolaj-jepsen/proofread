use super::*;
use crate::review_index;
use crate::review_state::ReviewState;
use proofread_workspace_store::SavedSubject;

/// Below this width the path is the repository and the review only.
const MIDDLE_ROOM: Rems = proofread_theme::at_base(900.);

/// What gives way first when the path is short of room: the larger, the sooner.
const MIDDLE_SHRINK: f32 = 60.;
const REPOSITORY_SHRINK: f32 = 20.;

struct ReviewOnScreen {
    heading: &'static str,
    title: String,
    name: String,
}

impl Proofread {
    /// The title bar's one path: the repository, where in it, the review, and
    /// the one control that opens a list.
    pub(super) fn render_path(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let on_screen = self.review_on_screen(cx);
        let roomy = window.viewport_size().width >= MIDDLE_ROOM.to_pixels(window.rem_size());
        let mut parts = self.path_root(on_screen.is_some(), cx);
        if roomy {
            parts.extend(self.path_middle(on_screen.is_some(), cx));
        }
        parts.extend(self.path_review(on_screen, cx));
        let separator = cx.theme().muted_foreground;
        let mut path = div()
            .id("proofread-path")
            .role(Role::Navigation)
            .test_support()
            .aria_label("Where you are")
            .flex()
            .items_center()
            .min_w_0()
            .gap_1();
        for (index, part) in parts.into_iter().enumerate() {
            if index > 0 {
                path = path.child(
                    div()
                        .flex_shrink_0()
                        .text_size(proofread_theme::BODY)
                        .text_color(separator)
                        .child("/"),
                );
            }
            path = path.child(part);
        }
        path.child(self.render_path_picker(cx)).into_any_element()
    }

    fn path_root(&self, in_review: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if let Some(opening) = self.opening_repository_label() {
            return vec![path_status(opening, cx)];
        }
        let local = self.local.read(cx);
        let is_local = self.active == Some(ActiveSource::Local);
        if is_local || in_review && local.summary().is_some() {
            let Some(summary) = local.summary() else {
                let words = match local.state() {
                    LocalRepositoryState::Opening { path } => {
                        format!("Opening {}…", display_name(path))
                    }
                    LocalRepositoryState::Failed { path, .. } => display_name(path),
                    _ => NO_REPOSITORY.to_owned(),
                };
                return vec![path_status(words, cx)];
            };
            let name = summary.repository_name();
            let here = !in_review && !self.reviewing(cx);
            let go = Button::new("proofread-titlebar-repository")
                .ghost()
                .icon(IconName::Folder)
                .min_w(rems(2.))
                .max_w(rems(12.))
                .label(name.clone())
                .accessibility_label(name.clone())
                .tooltip(if here {
                    name
                } else {
                    format!("{name}\nBack to the repository")
                })
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.back_to_repository(window, cx);
                }));
            return vec![path_place(go, here, REPOSITORY_SHRINK, cx).into_any_element()];
        }
        let mut parts = vec![
            div()
                .id("proofread-title")
                .role(Role::Heading)
                .test_support()
                .aria_label(APP_NAME)
                .flex_shrink_0()
                .text_size(proofread_theme::BODY)
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(APP_NAME)
                .into_any_element(),
        ];
        if !in_review {
            let (context, _) = self.source_identity(cx);
            parts.push(path_status(context, cx));
        }
        parts
    }

    /// Where in the repository: the branch checked out, or its pull requests.
    fn path_middle(&self, in_review: bool, cx: &App) -> Option<AnyElement> {
        let local = self.local.read(cx);
        let summary = local.summary();
        let pull_request = match self.named_review().map(|known| known.review.subject()) {
            Some(SavedSubject::PullRequest(pull)) => Some(Some(pull.address.as_str())),
            _ if in_review && matches!(self.active, Some(ActiveSource::Forge { .. })) => Some(None),
            _ => None,
        };
        let on_path = in_review || self.active == Some(ActiveSource::Local);
        if !on_path || self.opening_repository.is_some() {
            return None;
        }
        let (words, spoken) = match pull_request {
            Some(address) => {
                let words = pull_requests_of(
                    address,
                    summary.map(|summary| summary.repository_name()).as_deref(),
                );
                (words.clone(), words)
            }
            None => {
                let head = summary?.head();
                let words = match head {
                    HeadState::Branch { name } => name.clone(),
                    other => local_git::head_label(other),
                };
                let spoken = format!("Checked out: {words}");
                (words, spoken)
            }
        };
        let tooltip = spoken.clone();
        Some(
            div()
                .id("proofread-titlebar-middle")
                .role(Role::Label)
                .test_support()
                .aria_label(spoken)
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                })
                .min_w_0()
                .max_w(rems(16.))
                .flex_shrink(MIDDLE_SHRINK)
                .px_2()
                .truncate()
                .text_size(proofread_theme::BODY)
                .text_color(cx.theme().muted_foreground)
                .child(words)
                .into_any_element(),
        )
    }

    fn path_review(
        &self,
        on_screen: Option<ReviewOnScreen>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let name = match &on_screen {
            Some(review) => review.name.clone(),
            None => self.named_review().map(review_index::name)?,
        };
        let reviewing = on_screen.is_some() || self.reviewing(cx);
        let go = Button::new("proofread-titlebar-review")
            .ghost()
            .icon(IconName::FileText)
            .min_w(rems(2.))
            .label(name.clone())
            .accessibility_label(format!("Review {name}"))
            .tooltip(if reviewing {
                format!("{name}\nSwitch review")
            } else {
                format!("{name}\nReturn to this review, at the revisions it was pinned to")
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if reviewing {
                    this.run_command("switch-review", window, cx);
                } else {
                    this.return_to_named_review(window, cx);
                }
            }));
        let place = path_place(go, reviewing, 1., cx);
        Some(match on_screen {
            // The review's title is the page's heading, wherever it is drawn.
            Some(review) => place
                .id(review.heading)
                .role(Role::Heading)
                .test_support()
                .aria_label(review.title)
                .into_any_element(),
            None => place.into_any_element(),
        })
    }

    /// Opens the one list of reviews, branches and repositories, and says how
    /// many of the reviews wait for you.
    fn render_path_picker(&self, cx: &mut Context<Self>) -> Button {
        let entries = self.review_entries(cx);
        let waiting = self.waiting_reviews(&entries, cx).len();
        let asking = entries
            .iter()
            .filter(|entry| entry.state.is_some_and(ReviewState::asks_for_you))
            .count();
        let updated = self.updated_total(cx);
        let status = if waiting == 0 && updated > 0 {
            Some(format!("{updated} updated"))
        } else if asking + waiting > 0 {
            Some(needs_you(asking + waiting))
        } else {
            None
        };
        let open = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.kind.lists_places());
        let choose = Button::new("proofread-review-switch")
            .ghost()
            .flex_shrink_0()
            .selected(open)
            .tooltip_with_action(
                "Switch review or repository",
                &crate::SwitchReview,
                Some(WORKSPACE_KEY_CONTEXT),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.run_command("switch-review", window, cx);
            }));
        let named = self.named_review().is_some() || self.review_on_screen(cx).is_some();
        match (named, status) {
            (false, status) => choose
                .label(status.map_or_else(
                    || "Reviews".to_owned(),
                    |status| format!("Reviews · {status}"),
                ))
                .dropdown_caret(true),
            (true, Some(status)) => choose
                .accessibility_label(format!("Switch review or repository · {status}"))
                .label(status)
                .dropdown_caret(true),
            (true, None) => choose
                .icon(gpui_kit::component::Icon::new(IconName::ChevronDown))
                .accessibility_label("Switch review or repository"),
        }
    }

    fn review_on_screen(&self, cx: &App) -> Option<ReviewOnScreen> {
        if !self.files_navigator(cx) {
            return None;
        }
        match self.selected_entry(cx)? {
            SelectedEntry::Branch => {
                let title = branch::title(self.review.branch.as_ref()?);
                Some(ReviewOnScreen {
                    heading: "proofread-branch-title",
                    name: title.clone(),
                    title,
                })
            }
            SelectedEntry::Forge { review, .. } => {
                let title = review.title().to_owned();
                Some(ReviewOnScreen {
                    heading: "proofread-review-title",
                    name: match review_header::forge_review_number(&review) {
                        Some(number) => format!("{number} {title}"),
                        None => title.clone(),
                    },
                    title,
                })
            }
            _ => None,
        }
    }
}

fn path_status(words: String, cx: &App) -> AnyElement {
    div()
        .id("proofread-context")
        .role(Role::Status)
        .test_support()
        .aria_label(words.clone())
        .text_size(proofread_theme::SMALL)
        .text_color(cx.theme().muted_foreground)
        .child(words)
        .into_any_element()
}

/// The weight stays the same for the place on screen and the others, so moving
/// between them moves nothing in the path.
fn path_place(go: Button, here: bool, shrink: f32, cx: &App) -> gpui_kit::Div {
    div().flex().min_w_0().flex_shrink(shrink).child(
        go.selected(here)
            .font_semibold()
            .when(!here, |button| {
                button.text_color(cx.theme().muted_foreground)
            })
            .min_w_0()
            .flex_shrink(1.),
    )
}

fn needs_you(count: usize) -> String {
    format!("{count} {} you", if count == 1 { "needs" } else { "need" })
}

/// The pull requests are named with their repository unless it is the one the
/// path already starts with.
fn pull_requests_of(address: Option<&str>, open: Option<&str>) -> String {
    let place = address
        .and_then(review_index::short_place)
        .map(|place| place.split('#').next().unwrap_or_default().to_owned());
    match place {
        Some(place) if place.rsplit('/').next() != open => format!("{place} pull requests"),
        _ => "Pull requests".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{needs_you, pull_requests_of};

    #[test]
    fn the_count_of_reviews_that_need_you_agrees_in_number() {
        assert_eq!(needs_you(1), "1 needs you");
        assert_eq!(needs_you(2), "2 need you");
    }

    #[test]
    fn a_pull_request_of_another_repository_says_so_in_the_path() {
        let address = Some("https://github.com/octo/proofread/pull/12");
        assert_eq!(
            pull_requests_of(address, Some("proofread")),
            "Pull requests"
        );
        assert_eq!(
            pull_requests_of(address, Some("notes")),
            "octo/proofread pull requests"
        );
        assert_eq!(
            pull_requests_of(address, None),
            "octo/proofread pull requests"
        );
        assert_eq!(pull_requests_of(None, Some("notes")), "Pull requests");
    }
}
