//! A file's name comes from the branch under review, so it is hostile: it is
//! only ever one whole argument, or part of one, of a program that is started
//! without a shell.

mod checkout;
mod command;
mod environment;
mod launch;
mod lookup;
mod programs;

pub use checkout::{NotInCheckout, file_in, read_text};
pub use command::{Command, CommandError};
pub use environment::{session_environment, variable};
pub use launch::{LaunchError, launch};
pub use lookup::find_program;
pub use programs::{EDITORS, Editor, editor};

use std::ffi::OsString;
use std::path::PathBuf;

/// A program to start. The path is absolute, so no directory decides which
/// program it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
}
