//! The diff the reviewer reads, below the window that composes it.
//!
//! [`presentation`] prepares a comparison for display away from the UI thread;
//! [`lines`] keeps a patch's lines in the order the diff draws them and moves
//! the selected line through them; [`scroll`] knows the reading position and
//! what the diff's scroll shows, from sentinels painted with the diff. They
//! take the comparison, the tools and the diff's state as inputs; the detail
//! pane that draws the review around them stays with the window.

pub mod lines;
pub mod presentation;
pub mod scroll;
