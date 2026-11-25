//! Proofread's extension hosting capability.
//!
//! Extensions are local [GPUI Shell](gpui_shell) scripts loaded at runtime, not
//! compiled Rust modules. This crate owns the narrow lifecycle around them:
//! inert manifest discovery, an explicit approval decision, loading under the
//! manifest's own capability grant, and one bounded native slot in which an
//! approved script view is drawn.
//!
//! It deliberately knows nothing about reviews, Git, or provider requests. A
//! loaded view is a view; exchanging review data with a script is a later
//! boundary.
//!
//! # Authority
//!
//! Approval grants exactly what the plugin's own `gpui-shell.json` requests,
//! starting from the empty set. The fixture plugin requests storage in its own
//! data directory and nothing else: there is no network, subprocess, raw
//! repository filesystem, or checkout capability in its grant.
//!
//! These are in-process capability restrictions, not operating-system
//! isolation. A plugin's script runs inside the Proofread process, and a
//! hostile script is not sandboxed from the host the way a separate process
//! would be.

mod authority;
mod bridge;
mod catalog;
mod host;
mod slot;
mod sources;
mod surface;

pub use bridge::{
    ComparisonResultRow, ComparisonToolContribution, ComparisonToolSelection,
    PluginComparisonError, PluginComparisonResult,
};
pub use host::{DiscoveryProblem, ExtensionHost, LoadFailure, PluginEntry, PluginStatus};
pub use slot::PluginSlot;
pub use sources::ExtensionSources;

use gpui_kit::{App, Rems, rems};

/// The bounded height of the plugin slot, in rems.
///
/// The slot is a band, not a dock: an approved plugin view draws inside a
/// defined region below the review content and cannot take over the workspace.
pub const PLUGIN_SLOT_HEIGHT: Rems = rems(18.);

/// The shortest the plugin slot may become before the main comparison keeps
/// its own minimum.
///
/// The slot is subordinate: when the window is too short for both, it gives up
/// height first rather than pushing the comparison out of view.
pub const PLUGIN_SLOT_MIN_HEIGHT: Rems = rems(6.);

/// Initialize the script runtime's base layer and style surface.
///
/// Call this once at application startup, before creating an
/// [`ExtensionHost`] or opening a window.
pub fn init(cx: &mut App) {
    gpui_shell::init(cx);
}
