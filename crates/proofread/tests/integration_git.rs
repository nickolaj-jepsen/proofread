#[path = "integration/branch_review.rs"]
mod branch_review;
#[path = "integration/checkout.rs"]
mod checkout;
#[path = "integration/code_navigation.rs"]
mod code_navigation;
#[path = "integration/fetch.rs"]
mod fetch;
#[path = "integration/follow_file.rs"]
mod follow_file;
#[path = "integration/history_search.rs"]
mod history_search;
#[path = "integration/local_git.rs"]
mod local_git;
#[path = "integration/remote_repository.rs"]
mod remote_repository;
#[path = "integration/uncommitted.rs"]
mod uncommitted;

#[allow(dead_code)]
#[path = "integration/support/mod.rs"]
mod support;
