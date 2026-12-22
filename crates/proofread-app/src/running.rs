//! One Proofread for each state directory: a later command hands its repository to the one that
//! runs. The lock says who that is; a socket left behind by a crash says nothing.

use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use proofread::{ArrivalSender, RemoteLocation, RepositoryLocation};

const LOCK: &str = "running.lock";
const SOCKET: &str = "running.sock";
const TAKEN: u8 = b'+';
const LONGEST: u64 = 64 * 1024;
/// The one that runs may hold the lock and not listen yet.
const STARTING: Duration = Duration::from_secs(2);
const ANSWER: Duration = Duration::from_secs(2);

/// Held for as long as this Proofread runs.
pub struct Running {
    directory: PathBuf,
    lock: File,
}

/// `None` when another Proofread runs with this state directory, or none can be told.
pub fn claim(directory: &Path) -> Option<Running> {
    std::fs::create_dir_all(directory).ok()?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join(LOCK))
        .ok()?;
    lock.try_lock().ok()?;
    Some(Running {
        directory: directory.to_path_buf(),
        lock,
    })
}

impl Running {
    /// Without a socket this Proofread runs all the same, and a later one opens its own window.
    pub fn listen(self, arrivals: ArrivalSender) -> io::Result<()> {
        let socket = self.directory.join(SOCKET);
        match std::fs::remove_file(&socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(&socket)?;
        std::thread::Builder::new()
            .name("proofread-arrivals".to_owned())
            .spawn(move || {
                let _lock = self.lock;
                for stream in listener.incoming().flatten() {
                    // One that fails gets no answer, and opens a window of its own.
                    let _ = take(stream, &arrivals);
                }
            })?;
        Ok(())
    }
}

fn take(mut stream: UnixStream, arrivals: &ArrivalSender) -> io::Result<()> {
    stream.set_read_timeout(Some(ANSWER))?;
    stream.set_write_timeout(Some(ANSWER))?;
    let mut message = Vec::new();
    (&stream).take(LONGEST).read_to_end(&mut message)?;
    if let Some(repository) = decode(&message)
        && arrivals.send(repository)
    {
        stream.write_all(&[TAKEN])?;
    }
    Ok(())
}

/// True once the Proofread that runs has taken the repository, or the wish to see its window.
pub fn hand_over(directory: &Path, repository: Option<&RepositoryLocation>) -> bool {
    let socket = directory.join(SOCKET);
    let deadline = Instant::now() + STARTING;
    let stream = loop {
        match UnixStream::connect(&socket) {
            Ok(stream) => break stream,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return false,
        }
    };
    ask(stream, &encode(repository)).unwrap_or(false)
}

fn ask(mut stream: UnixStream, message: &[u8]) -> io::Result<bool> {
    stream.set_read_timeout(Some(ANSWER))?;
    stream.set_write_timeout(Some(ANSWER))?;
    stream.write_all(message)?;
    stream.shutdown(Shutdown::Write)?;
    let mut answer = [0];
    stream.read_exact(&mut answer)?;
    Ok(answer == [TAKEN])
}

fn encode(repository: Option<&RepositoryLocation>) -> Vec<u8> {
    match repository {
        None => b"window".to_vec(),
        Some(RepositoryLocation::Local(path)) => [b"local ", path.as_os_str().as_bytes()].concat(),
        Some(RepositoryLocation::Remote(remote)) => format!("remote {remote}").into_bytes(),
    }
}

fn decode(message: &[u8]) -> Option<Option<RepositoryLocation>> {
    if message == b"window" {
        return Some(None);
    }
    if let Some(path) = message.strip_prefix(b"local ") {
        let path = PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()));
        return Some(Some(RepositoryLocation::Local(path)));
    }
    let remote = std::str::from_utf8(message.strip_prefix(b"remote ")?).ok()?;
    let remote = RemoteLocation::parse(remote)?.ok()?;
    Some(Some(RepositoryLocation::Remote(remote)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_names_the_same_repository_when_read() {
        let remote = RemoteLocation::parse("ssh://dev/srv/app")
            .expect("remote")
            .expect("usable");
        let odd = PathBuf::from(std::ffi::OsString::from_vec(b"/no/such\n\xff".to_vec()));
        for named in [
            None,
            Some(RepositoryLocation::Local(odd)),
            Some(RepositoryLocation::Remote(remote)),
        ] {
            assert_eq!(decode(&encode(named.as_ref())), Some(named));
        }
        assert_eq!(decode(b"something newer"), None);
    }

    #[test]
    fn only_the_first_claims_and_it_takes_what_the_next_one_names() {
        let state = tempfile::tempdir().expect("a state directory");
        // What a crash leaves behind.
        drop(UnixListener::bind(state.path().join(SOCKET)).expect("a socket"));
        let running = claim(state.path()).expect("nothing runs yet");
        assert!(claim(state.path()).is_none());
        let (sender, arrivals) = proofread::arrivals();
        running.listen(sender).expect("listen");
        assert!(hand_over(state.path(), None));
        assert!(claim(state.path()).is_none(), "it still runs");
        drop(arrivals);
        assert!(
            !hand_over(state.path(), None),
            "a window that has gone takes nothing"
        );
    }

    #[test]
    fn a_claim_ends_with_the_one_that_held_it() {
        let state = tempfile::tempdir().expect("a state directory");
        drop(claim(state.path()).expect("nothing runs yet"));
        assert!(claim(state.path()).is_some());
    }
}
