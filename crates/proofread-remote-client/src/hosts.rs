//! The connections to every host in use, and the reads made over them.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use proofread_git::{HistoryPage, Problem, RepositoryOpen};
use proofread_remote_protocol::{Answer, Request};

use crate::{Alias, Connection, Connector};

/// The most commits a host may claim its history holds: the total sizes a
/// list, so a peer's made-up count must not size it.
const MAX_HISTORY_TOTAL: usize = 10_000_000;

/// One connection per host, started on the first read and shared by every
/// read after it. A connection that has closed is started again by the next
/// read.
///
/// Each read blocks its thread until the helper answers, so callers make them
/// off the UI thread, as they make local reads.
pub struct RemoteHosts {
    connector: Arc<dyn Connector>,
    connections: Mutex<HashMap<Alias, Arc<Connection>>>,
}

impl RemoteHosts {
    /// Reach hosts through `connector`.
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        Self {
            connector,
            connections: Mutex::new(HashMap::new()),
        }
    }

    /// The open connection to `alias`, started if there is none.
    pub fn connection(&self, alias: &Alias) -> Result<Arc<Connection>, Problem> {
        // Held while connecting, so two reads never start two helpers.
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(connection) = connections.get(alias)
            && !connection.is_closed()
        {
            return Ok(Arc::clone(connection));
        }
        let connection = Arc::new(Connection::open(self.connector.as_ref(), alias)?);
        connections.insert(alias.clone(), Arc::clone(&connection));
        Ok(connection)
    }

    /// `proofread_git::open` of `path` on `alias`.
    pub fn open(&self, alias: &Alias, path: &Path) -> RepositoryOpen {
        let request = Request::Open {
            path: path.to_path_buf(),
        };
        let unusable = |problem: String| RepositoryOpen::Unusable {
            path: path.to_path_buf(),
            problem,
        };
        match self.call(alias, request) {
            Ok(Answer::Open(opened)) => opened,
            Ok(other) => unusable(unexpected(alias, other).message().to_owned()),
            Err(problem) => unusable(problem.message().to_owned()),
        }
    }

    /// `proofread_git::read_history_at` on `alias`.
    pub fn read_history_at(
        &self,
        alias: &Alias,
        path: &Path,
        target: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, Problem> {
        let request = Request::ReadHistoryAt {
            path: path.to_path_buf(),
            target: target.map(str::to_owned),
            after: after.map(str::to_owned),
            limit,
        };
        match self.call(alias, request)? {
            Answer::History(page) => page.map(|page| page.with_total_at_most(MAX_HISTORY_TOTAL)),
            other => Err(unexpected(alias, other)),
        }
    }

    fn call(&self, alias: &Alias, request: Request) -> Result<Answer, Problem> {
        self.connection(alias)?.call(request)
    }
}

/// The problem for an answer of the wrong kind, or a refusal.
fn unexpected(alias: &Alias, answer: Answer) -> Problem {
    match answer {
        Answer::Refused(reason) => Problem::new(reason),
        _ => Problem::new(format!("The helper on {alias} answered another question.")),
    }
}
