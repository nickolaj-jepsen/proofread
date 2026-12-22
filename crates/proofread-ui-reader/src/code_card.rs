//! What is known of a name, under its line.

use std::rc::Rc;

use gpui_kit::{AnyElement, App, FocusHandle, IntoElement as _, Window, div};

use crate::names::{NameAsk, NamePick};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeCard {
    pub pick: NamePick,
    pub state: CardState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardState {
    /// The reviewer has not let servers read this repository's code yet.
    AskToAllow { repository: String, server: String },
    /// With what is being done: `Indexing Rust… 40%`.
    Working(String),
    /// With whether asking again may help, and whether the settings may.
    Failed {
        problem: String,
        retry: bool,
        settings: bool,
    },
    /// The server knows of no definition.
    Nothing,
    Found {
        definitions: Vec<CardDefinition>,
        /// Which of them is shown, once one is.
        chosen: Option<usize>,
        /// What may be missing, a sentence each.
        notes: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardDefinition {
    /// The path in the repository, or the name of a dependency's file.
    pub path: String,
    pub line: usize,
    /// `a1b2c3d`, `base`, or nothing outside the repository.
    pub revision: Option<String>,
    pub is_changed_here: bool,
    pub first_line: usize,
    pub excerpt: Vec<String>,
}

pub type NameHandler = Rc<dyn Fn(NameAsk, &mut Window, &mut App)>;

/// The card. `focus` holds the keyboard while it is open.
pub fn render(
    _card: &CodeCard,
    _focus: &FocusHandle,
    _ask: &NameHandler,
    _window: &mut Window,
    _cx: &mut App,
) -> AnyElement {
    div().into_any_element()
}
