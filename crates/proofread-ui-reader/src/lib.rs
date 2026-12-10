//! The diff the reviewer reads, below the window that composes it.
//!
//! [`presentation`] prepares a comparison for display away from the UI thread;
//! [`lines`] keeps a patch's lines in the order the diff draws them and moves
//! the selected line through them; [`scroll`] knows the reading position and
//! what the diff's scroll shows, from sentinels painted with the diff. They
//! take the comparison, the tools and the diff's state as inputs; the detail
//! pane that draws the review around them stays with the window.
//!
//! The data the pane takes also lives here: [`files`] is the changed-file list
//! (each file's change in words, and its row), [`coverage`] what the workspace
//! knows of coverage, [`pick`] the line the reviewer picked and [`chosen`] how
//! the chosen option of a switch reads. [`composer`] draws the composer, the
//! editor placed in the diff where a finding is written, from a snapshot the
//! window owns, and reports what the reviewer asked for through handlers.

pub mod chosen;
pub mod composer;
pub mod coverage;
pub mod files;
mod identity;
pub mod lines;
pub mod pick;
pub mod presentation;
pub mod scroll;
