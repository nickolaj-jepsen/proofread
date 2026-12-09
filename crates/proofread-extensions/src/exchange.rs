//! Host-managed provider requests.
//!
//! A forge provider cannot reach the network and is never given an account
//! token. When it needs data it answers a review request with a *fetch*: a
//! bounded list of read-only requests by path. The host resolves each path
//! against the provider's API base, attaches the connected account's credential
//! when there is one, performs the requests on a background thread, and calls
//! the provider again with the responses. The provider therefore computes from
//! plain data, and the credential exists only inside this module's
//! [`perform`], on the host's side of the boundary.
//!
//! A fetch's requests are read, and every request is checked, by
//! `proofread_forge_protocol::translate_fetch` and `ProviderRequest::new`;
//! this module only performs them.
//!
//! # Rules the host enforces
//!
//! - Only `GET` is expressible in a fetch. A write (a reply, a submitted
//!   review) is a different contract: a provider *prepares* it, Proofread shows
//!   it to the reviewer, and only the reviewer's confirmation makes the host
//!   send it through [`perform_write`], once.
//! - A path is origin-relative: it starts with a single `/`, has no
//!   authority, backslash, whitespace, control character, fragment or `..`
//!   segment, so a provider cannot steer a request, or the credential, to
//!   another host.
//! - A provider chooses only the `Accept` header, from plain media-type
//!   characters; it cannot set `Authorization` or any other header.
//! - Requests per round, rounds per request, and bytes per response are
//!   bounded, and redirects are followed only a few times (and never carry the
//!   credential to another host).

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use proofread_forge_protocol::{ProviderRequest, ProviderResponse};

use crate::accounts::Secret;

/// The most fetch rounds one open may take before the host gives up.
pub(crate) const MAX_ROUNDS: u32 = 6;

/// The most bytes of one response the host reads.
pub(crate) const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// The most bytes of text responses handed back to the script in one call.
///
/// The runtime marshals strings under its own allowance, so file content does
/// not cross it at all: a provider refers to a content response by id and the
/// host reads the bytes itself.
pub(crate) const MAX_TEXT_BYTES: usize = 768 * 1024;

const MAX_LINK: usize = 2048;
const WORKERS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(20);

/// Why a round of requests produced no responses at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unreachable(pub(crate) String);

/// Performs one round of requests against `base`, attaching `token` to each.
///
/// This runs on a background thread. The one place the credential becomes a
/// header is here; the response carries only whether it was attached.
pub(crate) fn perform(
    base: &str,
    token: Option<&Secret>,
    requests: &[ProviderRequest],
) -> Result<Vec<ProviderResponse>, Unreachable> {
    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(3))
        .user_agent("Proofread")
        .build()
        .map_err(|_| Unreachable("the network client could not start".to_owned()))?;
    let base = base.trim_end_matches('/');

    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Result<ProviderResponse, Unreachable>>>> =
        requests.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(requests.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(request) = requests.get(index) else {
                        return;
                    };
                    let outcome = one(&client, base, token, request);
                    *slots[index].lock().unwrap() = Some(outcome);
                }
            });
        }
    });
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap()
                .unwrap_or_else(|| Err(Unreachable("a request was not performed".to_owned())))
        })
        .collect()
}

fn one(
    client: &reqwest::blocking::Client,
    base: &str,
    token: Option<&Secret>,
    request: &ProviderRequest,
) -> Result<ProviderResponse, Unreachable> {
    use std::io::Read as _;

    let mut builder = client.get(format!("{base}{}", request.path()));
    if let Some(accept) = request.accept() {
        builder = builder.header(reqwest::header::ACCEPT, accept);
    }
    if let Some(token) = token {
        let mut value =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| Unreachable("the connected token cannot be sent".to_owned()))?;
        value.set_sensitive(true);
        builder = builder.header(reqwest::header::AUTHORIZATION, value);
    }
    let response = builder.send().map_err(describe)?;
    let status = response.status().as_u16();
    let link = response
        .headers()
        .get(reqwest::header::LINK)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= MAX_LINK)
        .map(str::to_owned);
    let mut body = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| Unreachable("the response was interrupted".to_owned()))?;
    let body = (body.len() <= MAX_RESPONSE_BYTES).then_some(body);
    Ok(ProviderResponse {
        id: request.id().to_owned(),
        status,
        authenticated: token.is_some(),
        body_use: request.body(),
        body,
        link,
    })
}

/// One write a provider prepared and the reviewer confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WriteRequest {
    /// An origin-relative path, resolved against the provider's API base.
    pub(crate) path: String,
    /// The JSON text of the body, exactly as the reviewer was shown it.
    pub(crate) body: String,
    pub(crate) accept: Option<String>,
}

/// What the forge answered to a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WriteResponse {
    pub(crate) status: u16,
    pub(crate) body: Option<Vec<u8>>,
}

/// Why a write ended without any answer. The forge may or may not have acted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NoAnswer(pub(crate) String);

/// Sends one write with `token`, once.
///
/// There are no retries and no redirects: a redirected `POST` could be turned
/// into a different request, and a retry could post twice. This runs on a
/// background thread and is the one place a credential is attached to a write.
pub(crate) fn perform_write(
    base: &str,
    token: Option<&Secret>,
    request: &WriteRequest,
) -> Result<WriteResponse, NoAnswer> {
    use std::io::Read as _;

    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Proofread")
        .build()
        .map_err(|_| NoAnswer("the network client could not start".to_owned()))?;
    let url = format!("{}{}", base.trim_end_matches('/'), request.path);
    let mut builder = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(request.body.clone());
    if let Some(accept) = &request.accept {
        builder = builder.header(reqwest::header::ACCEPT, accept.as_str());
    }
    if let Some(token) = token {
        let mut value =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| NoAnswer("the connected token cannot be sent".to_owned()))?;
        value.set_sensitive(true);
        builder = builder.header(reqwest::header::AUTHORIZATION, value);
    }
    let response = builder
        .send()
        .map_err(|error| NoAnswer(describe(error).0))?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    let read = response
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut body);
    // The status line arrived, so the forge did answer; a body cut short is
    // still an answer, only one the provider cannot read.
    let body = (read.is_ok() && body.len() <= MAX_RESPONSE_BYTES).then_some(body);
    Ok(WriteResponse { status, body })
}

fn describe(error: reqwest::Error) -> Unreachable {
    let reason = if error.is_timeout() {
        "the request timed out"
    } else if error.is_connect() {
        "the connection was refused or could not be made"
    } else {
        "the request could not be completed"
    };
    Unreachable(reason.to_owned())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    use proofread_forge_protocol::BodyUse;

    use super::*;

    const TOKEN: &str = "made-up-token-not-a-credential";

    /// A one-shot fake server: it answers each connection with the next
    /// scripted response and returns the raw request heads it saw.
    fn fake(responses: Vec<String>) -> (u16, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let mut heads = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut chunk = [0u8; 1024];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut chunk).unwrap();
                    if read == 0 {
                        break;
                    }
                    head.extend_from_slice(&chunk[..read]);
                }
                heads.push(String::from_utf8_lossy(&head).to_lowercase());
                stream.write_all(response.as_bytes()).unwrap();
            }
            heads
        });
        (port, seen)
    }

    fn redirect(location: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    fn ok() -> String {
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_owned()
    }

    fn carries_token(head: &str) -> bool {
        head.contains(&format!("authorization: bearer {TOKEN}"))
    }

    fn request() -> ProviderRequest {
        ProviderRequest::new("one", "/start", None, BodyUse::Text, "test").unwrap()
    }

    #[test]
    fn a_redirect_within_the_host_keeps_the_token() {
        let (port, seen) = fake(vec![redirect("/elsewhere"), ok()]);
        let token = Secret::new(TOKEN);
        let base = format!("http://127.0.0.1:{port}");
        let answers = perform(&base, Some(&token), &[request()]).unwrap();
        assert_eq!(answers[0].status, 200);
        let heads = seen.join().unwrap();
        assert!(heads[0].starts_with("get /start "));
        assert!(heads[1].starts_with("get /elsewhere "));
        assert!(carries_token(&heads[0]) && carries_token(&heads[1]));
    }

    /// "Another host" is a different host name *and* a different port, which
    /// is what reqwest compares before it drops `Authorization`.
    #[test]
    fn a_redirect_to_another_host_does_not_carry_the_token() {
        let (other_port, other_seen) = fake(vec![ok()]);
        let (port, seen) = fake(vec![redirect(&format!(
            "http://localhost:{other_port}/stolen"
        ))]);
        let token = Secret::new(TOKEN);
        let base = format!("http://127.0.0.1:{port}");
        let answers = perform(&base, Some(&token), &[request()]).unwrap();
        assert_eq!(answers[0].status, 200, "the redirect was followed");
        assert!(carries_token(&seen.join().unwrap()[0]));
        let heads = other_seen.join().unwrap();
        assert!(heads[0].starts_with("get /stolen "));
        assert!(
            !heads[0].contains("authorization"),
            "the token reached another host: {}",
            heads[0]
        );
    }

    #[test]
    fn a_write_is_not_redirected() {
        let (port, seen) = fake(vec![redirect("/elsewhere")]);
        let token = Secret::new(TOKEN);
        let write = WriteRequest {
            path: "/reply".to_owned(),
            body: "{}".to_owned(),
            accept: None,
        };
        let answer =
            perform_write(&format!("http://127.0.0.1:{port}"), Some(&token), &write).unwrap();
        assert_eq!(answer.status, 302);
        assert_eq!(seen.join().unwrap().len(), 1, "no second request was made");
    }
}
