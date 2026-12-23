//! The code under review is hostile: a server reads it, and may start what it
//! names. It is given a copy of one revision, never a checkout, and as little
//! else as the platform lets it be given.

mod answers;
mod client;
mod folders;
mod process;
mod question;
mod rust_tests;
mod sandbox;
mod servers;
mod service;
mod session;
#[cfg(all(test, unix))]
mod tests;
mod uri;
mod wire;

pub use question::{
    Answer, Definition, Failure, Found, Language, Place, Progress, Question, Source, Stage,
};
pub use servers::is_server;
pub use service::{Ask, Isolation, Languages, MAX_SOURCE_BYTES, Tree};
