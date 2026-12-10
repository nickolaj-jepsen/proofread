//! Proofread's helper on a remote host.
//!
//! [`serve`] answers the app's requests (`proofread_remote_protocol`) by
//! running the same `proofread-git` reads the app runs locally. It reads
//! requests until its input ends, then returns: the helper lives only as long
//! as the connection that started it.
//!
//! Each request is answered on its own thread, so a slow read does not hold
//! back the others, and each opens and drops its own repository as the app
//! does.

use std::io::{self, BufReader, Read, Write};
use std::sync::Mutex;

use proofread_remote_protocol::{
    Answer, AnswerFrame, FrameError, FrameId, Hello, Request, RequestFrame, read_frame, read_line,
    write_frame,
};

/// Answer requests read from `input` on `output` until `input` ends.
///
/// Both sides open with a [`Hello`]; a peer of another build is refused with
/// an error naming both. A line that is not a request but carries an id is
/// answered with [`Answer::Refused`]; one with no id ends the connection.
pub fn serve(input: impl Read, output: impl Write + Send) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let output = Mutex::new(output);
    send(&output, &Hello::current())?;
    let hello: Hello = match read_frame(&mut input) {
        Ok(Some(hello)) => hello,
        Ok(None) => return Ok(()),
        Err(error) => return Err(io::Error::other(error.to_string())),
    };
    hello.check().map_err(io::Error::other)?;
    std::thread::scope(|scope| {
        loop {
            let line = match read_line(&mut input) {
                Ok(Some(line)) => line,
                Ok(None) => return Ok(()),
                Err(FrameError::Io(error)) => return Err(error),
                Err(error) => return Err(io::Error::other(error.to_string())),
            };
            match serde_json::from_slice::<RequestFrame>(&line) {
                Ok(RequestFrame { id, request }) => {
                    let output = &output;
                    scope.spawn(move || {
                        let answer = answer(request);
                        // A peer that has gone cannot be told.
                        send(output, &AnswerFrame { id, answer }).ok();
                    });
                }
                Err(error) => {
                    let Ok(FrameId { id }) = serde_json::from_slice(&line) else {
                        return Err(io::Error::other(format!(
                            "a request could not be read: {error}"
                        )));
                    };
                    let answer = Answer::Refused(format!(
                        "The helper on this host does not understand the request: {error}"
                    ));
                    send(&output, &AnswerFrame { id, answer })?;
                }
            }
        }
    })
}

/// Run one request's read.
fn answer(request: Request) -> Answer {
    match request {
        Request::Open { path } => Answer::Open(proofread_git::open(&path)),
        Request::ReadHistoryAt {
            path,
            target,
            after,
            limit,
        } => Answer::History(proofread_git::read_history_at(
            &path,
            target.as_deref(),
            after.as_deref(),
            limit,
        )),
        // A request a newer protocol declares and this helper does not answer.
        _ => Answer::Refused("The helper on this host cannot answer this request.".to_owned()),
    }
}

fn send(output: &Mutex<impl Write>, message: &impl serde::Serialize) -> io::Result<()> {
    let mut output = output
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    write_frame(&mut *output, message)
}
