//! The commit header's **Review** menu: the reviews a commit can start.
//!
//! Showing a commit is only looking at it; a review starts here and nowhere
//! else in the history, so browsing creates no reviews. Every item is a branch
//! review, two pinned revisions and a mode, so a review started from a commit
//! takes findings, marks and the handoff like any other and is reopened after a
//! restart. A side chosen as a commit is pinned by its full id, which always
//! resolves to the same commit, never by a short one that can grow ambiguous.

use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

use super::*;

/// What an item of the menu reviews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PresetKind {
    /// The commit alone: its first parent to it.
    Commit,
}

impl PresetKind {
    /// The kind's name in the item's identity.
    fn name(self) -> &'static str {
        match self {
            Self::Commit => "commit",
        }
    }
}

/// One item of the menu: the review it starts, or why it cannot.
pub(super) struct ReviewPreset {
    kind: PresetKind,
    label: String,
    request: Result<BranchRequest, &'static str>,
}

impl ReviewPreset {
    /// The item's identity: `proofread-review-preset/<kind>`.
    fn id(&self) -> String {
        format!("proofread-review-preset/{}", self.kind.name())
    }

    /// What the item says: its name, or its name and why it is unavailable.
    fn words(&self) -> String {
        match &self.request {
            Ok(_) => self.label.clone(),
            Err(reason) => format!("{}: {reason}", self.label),
        }
    }
}

/// The reviews the commit on screen can start, in the menu's order.
pub(super) fn commit_presets(description: &CommitDescription) -> Vec<ReviewPreset> {
    let id = description.metadata().id();
    let pin = |id: &str| PinnedRevision::new(id, id);
    let alone = description
        .first_parent()
        .map(|parent| {
            BranchRequest::new(pin(parent.oid()), pin(id), BranchComparisonMode::MergeBase)
        })
        .ok_or("it has no parent to compare with");
    vec![ReviewPreset {
        kind: PresetKind::Commit,
        label: "This commit alone".to_owned(),
        request: alone,
    }]
}

/// The header's **Review** button and the menu it opens.
pub(super) fn review_menu_button(
    presets: Vec<ReviewPreset>,
    view: Entity<Proofread>,
) -> AnyElement {
    let presets = Rc::new(presets);
    Button::new("proofread-review-menu")
        .small()
        .outline()
        .flex_shrink_0()
        .label("Review")
        .dropdown_caret(true)
        .accessibility_label("Review this commit")
        .dropdown_menu(move |menu, _, _| {
            presets.iter().fold(menu, |menu, preset| {
                let id = preset.id();
                let words = preset.words();
                let item = PopupMenuItem::element({
                    let words = words.clone();
                    move |_, _| {
                        div()
                            .id(gpui_kit::ElementId::Name(id.clone().into()))
                            .role(Role::MenuItem)
                            .test_support()
                            .aria_label(words.clone())
                            .child(words.clone())
                    }
                })
                .accessibility_label(words);
                let item = match &preset.request {
                    Ok(request) => {
                        let request = request.clone();
                        let view = view.clone();
                        item.on_click(move |_, _, cx| {
                            let request = request.clone();
                            view.update(cx, |this, cx| this.start_preset_review(request, cx));
                        })
                    }
                    Err(_) => item.disabled(true),
                };
                menu.item(item)
            })
        })
        .into_any_element()
}

impl Proofread {
    /// Start the review a preset describes, or return to it: a request with
    /// the same names is the same review, with the same draft.
    fn start_preset_review(&mut self, request: BranchRequest, cx: &mut Context<Self>) {
        self.picker = None;
        self.leave_resume(cx);
        self.show_branch(request, cx);
    }
}
