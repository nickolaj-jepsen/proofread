//! `proofread`'s integration tests: one Cargo target with a module per area.
//!
//! Each file directly under `tests/` would be its own binary, and linking a
//! GPUI test binary costs far more than compiling a test file, so new areas
//! belong here as modules. Run one area with
//! `cargo test --locked -p proofread --test integration <module>::`.

mod branch_review;
mod checkout;
mod coverage;
mod follow_file;
mod forge_reviews;
mod github_pull_request;
mod handoff;
mod initial_state;
mod local_git;
mod navigation;
mod open_repository;
mod plugin_actions;
mod plugin_analyzer;
mod plugin_comparison;
mod plugin_composition;
mod plugin_families;
mod plugin_groups;
mod plugin_lifecycle;
mod plugin_side_by_side;
mod plugin_view;
mod private_findings;
mod reading_workspace;
mod remote_repository;
mod restore;
mod sample_review;
mod submission;
mod workspace_layout;

mod support;
mod uncommitted;
