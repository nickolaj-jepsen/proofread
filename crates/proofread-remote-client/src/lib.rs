//! Proofread's side of the helper on a remote host.
//!
//! * [`RemoteLocation`]: where a repository on another host is, read from
//!   `ssh://<alias>/<path>` or `<alias>:/<path>`.
//! * [`Connector`]: what starts the helper for a host. [`SshConnector`] is the
//!   product's; tests start the helper in a process or on a thread.
//! * [`Connection`]: one started helper, after the version handshake, with
//!   the requests in flight on it.
//! * [`RemoteHosts`]: one connection per host, and one method per read.
//!
//! Nothing here draws or holds window state: every read blocks its thread, and
//! the app makes it on a background thread as it makes a local read.

mod connection;
mod connector;
mod hosts;
mod location;

pub use connection::{Connection, Deadlines};
pub use connector::{Channel, Connector, Setup, SshConnector};
pub use hosts::RemoteHosts;
pub use location::{AddressProblem, Alias, RemoteLocation};
pub use proofread_remote_protocol::{ReviewSide, SideBlob, SideReview};
