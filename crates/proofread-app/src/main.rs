//! Proofread's desktop entry point.
//!
//! Process bootstrap lives in the application crate: assets, quit mode, the
//! native window, and the close-to-quit lifecycle.

fn main() {
    proofread::application().run(proofread::launch);
}
