use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use proofread_forge_protocol::{ProviderRequest, ProviderResponse};

use crate::accounts::{AccountStore, Secret, is_loopback_http, token_origin};

pub(crate) fn client_for(base: &str) -> reqwest::blocking::ClientBuilder {
    use_proxy_for(
        base,
        reqwest::blocking::Client::builder()
            .timeout(TIMEOUT)
            .user_agent("Proofread"),
    )
}

/// Keeps `builder`'s proxies, unless `base` is an `http` address on the
/// loopback host: that request stays on this computer, and a proxy set in the
/// environment (`HTTP_PROXY`, `ALL_PROXY`) would be handed the token in the
/// clear. An `https` address keeps its proxy: the proxy only tunnels it
/// (`CONNECT`) and never sees the header.
fn use_proxy_for(
    base: &str,
    builder: reqwest::blocking::ClientBuilder,
) -> reqwest::blocking::ClientBuilder {
    if is_loopback_http(base) {
        builder.no_proxy()
    } else {
        builder
    }
}

const MAX_REDIRECTS: usize = 3;

#[derive(Debug, PartialEq, Eq)]
enum Hop {
    Follow,
    Stop,
    TooMany,
}

/// Only a hop to the first request's origin (scheme, host and
/// port) is followed: the HTTP client drops `Authorization` when the host or
/// port changes but not the scheme, so an `https` read could otherwise be sent,
/// token included, over `http`.
fn hop(previous: &[reqwest::Url], next: &reqwest::Url) -> Hop {
    let Some(first) = previous.first() else {
        return Hop::Stop;
    };
    if first.origin() != next.origin() {
        Hop::Stop
    } else if previous.len() > MAX_REDIRECTS {
        Hop::TooMany
    } else {
        Hop::Follow
    }
}

pub(crate) const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

const MAX_LINK: usize = 2048;
const WORKERS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(20);

/// Short, so that a connection the service or a sleeping computer has let go of
/// is seldom tried again.
const IDLE_CONNECTION: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreachable(pub String);

/// One client for each API address, so later reads use its connections again
/// instead of starting each with a new handshake. It holds no token: each
/// request carries the one connected when it is sent.
fn read_client(base: &str) -> Result<reqwest::blocking::Client, Unreachable> {
    static CLIENTS: Mutex<Option<HashMap<String, reqwest::blocking::Client>>> = Mutex::new(None);
    let mut clients = CLIENTS.lock().unwrap_or_else(PoisonError::into_inner);
    let clients = clients.get_or_insert_default();
    if let Some(client) = clients.get(base) {
        return Ok(client.clone());
    }
    let client = client_for(base)
        .pool_idle_timeout(IDLE_CONNECTION)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            match hop(attempt.previous(), attempt.url()) {
                Hop::Follow => attempt.follow(),
                Hop::Stop => attempt.stop(),
                Hop::TooMany => attempt.error("too many redirects"),
            }
        }))
        .build()
        .map_err(|_| Unreachable("the network client could not start".to_owned()))?;
    clients.insert(base.to_owned(), client.clone());
    Ok(client)
}

/// The token is read when the requests are sent, not when the job was built,
/// so the account used is the one connected at that moment. A caller must
/// therefore build the job and spawn it in one step; otherwise an account
/// could change between the reviewer's confirmation and the send.
pub fn perform(
    accounts: Option<&AccountStore>,
    provider: &str,
    base: &str,
    requests: &[ProviderRequest],
) -> Result<Vec<ProviderResponse>, Unreachable> {
    let token = accounts.and_then(|accounts| accounts.token(provider, base));
    read(token.as_ref(), base, requests)
}

/// As [`perform`], with a token that is not kept anywhere yet.
pub fn perform_with(
    token: &Secret,
    base: &str,
    requests: &[ProviderRequest],
) -> Result<Vec<ProviderResponse>, Unreachable> {
    if token_origin(base).is_none() {
        return Err(Unreachable(
            "an access token is sent only to an https:// address".to_owned(),
        ));
    }
    read(Some(token), base, requests)
}

fn read(
    token: Option<&Secret>,
    base: &str,
    requests: &[ProviderRequest],
) -> Result<Vec<ProviderResponse>, Unreachable> {
    let base = base.trim_end_matches('/');
    let client = read_client(base)?;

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

    let address = format!("{base}{}", request.path());
    let mut builder = match request.query() {
        // A GraphQL read: the protocol checked that it changes nothing.
        Some(query) => client
            .post(address)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(query.to_owned()),
        None => client.get(address),
    };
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteRequest {
    pub path: String,
    pub body: String,
    pub accept: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteResponse {
    pub status: u16,
    pub body: Option<Vec<u8>>,
}

/// Why a write ended without any answer. The forge may or may not have acted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoAnswer(pub String);

/// There are no retries and no redirects: a redirected `POST` could be turned
/// into a different request, and a retry could post twice.
///
/// The token is read when the write is sent, not when the job was built, so the
/// account used is the one connected at that moment. A caller must therefore
/// build the job and spawn it in one step; otherwise an account could change
/// between the reviewer's confirmation and the send.
pub fn perform_write(
    accounts: Option<&AccountStore>,
    provider: &str,
    base: &str,
    request: &WriteRequest,
) -> Result<WriteResponse, NoAnswer> {
    use std::io::Read as _;

    let token = accounts.and_then(|accounts| accounts.token(provider, base));
    let token = token.as_ref();
    let client = client_for(base)
        .redirect(reqwest::redirect::Policy::none())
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
    use std::path::PathBuf;
    use std::thread::JoinHandle;

    use proofread_forge_protocol::BodyUse;

    use super::*;

    const TOKEN: &str = "made-up-token-not-a-credential";
    const PROVIDER: &str = "fake";

    struct Connected {
        store: AccountStore,
        directory: PathBuf,
    }

    impl Connected {
        fn new(line: u32, base: &str) -> Self {
            let account = Self::empty(line);
            account.store.connect(PROVIDER, base, TOKEN).unwrap();
            account
        }

        fn empty(line: u32) -> Self {
            let directory = std::env::temp_dir()
                .join(format!("proofread-exchange-{}-{line}", std::process::id()));
            let _ = std::fs::remove_dir_all(&directory);
            let store = AccountStore::at(&directory);
            Self { store, directory }
        }

        fn write_file(&self, text: &str) {
            let accounts = self.directory.join("accounts");
            std::fs::create_dir_all(&accounts).unwrap();
            std::fs::write(accounts.join(format!("{PROVIDER}.token")), text).unwrap();
        }
    }

    impl Drop for Connected {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    /// A one-shot fake server: it answers each connection with the next
    /// scripted response and returns the raw request heads it saw.
    fn fake(responses: Vec<String>) -> (u16, JoinHandle<Vec<String>>) {
        fake_at(TcpListener::bind("127.0.0.1:0").unwrap(), responses)
    }

    fn fake_at(listener: TcpListener, responses: Vec<String>) -> (u16, JoinHandle<Vec<String>>) {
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

    const OTHER_PROVIDER: &str = "other";
    const OTHER_TOKEN: &str = "second-fake-value-not-a-credential";
    const UNCONNECTED: &str = "unconnected";

    fn authorization(head: &str) -> Option<&str> {
        head.lines()
            .find_map(|line| line.strip_prefix("authorization: "))
    }

    fn a_write() -> WriteRequest {
        WriteRequest {
            path: "/reply".to_owned(),
            body: "{}".to_owned(),
            accept: None,
        }
    }

    fn two_accounts(line: u32, base: &str) -> Connected {
        let account = Connected::new(line, base);
        account
            .store
            .connect(OTHER_PROVIDER, base, OTHER_TOKEN)
            .unwrap();
        account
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
        let base = format!("http://127.0.0.1:{port}");
        let account = Connected::new(line!(), &base);
        let answers = perform(Some(&account.store), PROVIDER, &base, &[request()]).unwrap();
        assert_eq!(answers[0].status, 200);
        let heads = seen.join().unwrap();
        assert!(heads[0].starts_with("get /start "));
        assert!(heads[1].starts_with("get /elsewhere "));
        assert!(carries_token(&heads[0]) && carries_token(&heads[1]));
    }

    #[test]
    fn later_reads_use_the_connection_again_with_the_token_of_the_moment() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut heads = Vec::new();
            for _ in 0..3 {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                heads.push(String::from_utf8_lossy(&head).to_lowercase());
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .unwrap();
            }
            heads
        });
        let account = two_accounts(line!(), &base);
        for provider in [PROVIDER, OTHER_PROVIDER, UNCONNECTED] {
            let answers = perform(Some(&account.store), provider, &base, &[request()]).unwrap();
            assert_eq!(answers[0].status, 200);
        }
        let heads = seen.join().unwrap();
        assert!(carries_token(&heads[0]));
        assert_eq!(
            authorization(&heads[1]),
            Some(format!("bearer {OTHER_TOKEN}").as_str())
        );
        assert_eq!(authorization(&heads[2]), None);
    }

    #[test]
    fn a_token_that_is_not_kept_is_sent_in_place_of_the_kept_one() {
        let (port, seen) = fake(vec![ok()]);
        let base = format!("http://127.0.0.1:{port}");
        let account = Connected::new(line!(), &base);
        let typed = Secret::access_token("another-made-up-token").unwrap();
        let answers = perform_with(&typed, &base, &[request()]).unwrap();
        assert!(answers[0].authenticated);
        let heads = seen.join().unwrap();
        assert!(heads[0].contains("authorization: bearer another-made-up-token"));
        assert_eq!(
            account.store.token(PROVIDER, &base).unwrap().expose(),
            TOKEN,
            "asking about a token does not keep it"
        );
        assert!(
            perform_with(&typed, "http://api.example.com", &[request()]).is_err(),
            "it is not sent where a kept token would not be"
        );
    }

    #[test]
    fn a_redirect_to_another_host_is_not_followed() {
        let (other_port, was_visited) = untouched();
        let (port, seen) = fake(vec![redirect(&format!(
            "http://localhost:{other_port}/stolen"
        ))]);
        let base = format!("http://127.0.0.1:{port}");
        let account = Connected::new(line!(), &base);
        let answers = perform(Some(&account.store), PROVIDER, &base, &[request()]).unwrap();
        assert_eq!(answers[0].status, 302, "the provider sees the redirect");
        assert!(carries_token(&seen.join().unwrap()[0]));
        assert!(!was_visited(), "the other host was contacted");
    }

    /// A listener nobody has connected to, and whether anyone has since.
    fn untouched() -> (u16, impl FnOnce() -> bool) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        (port, move || listener.accept().is_ok())
    }

    #[test]
    fn a_redirect_to_another_port_of_the_same_host_is_not_followed() {
        let (other_port, was_visited) = untouched();
        let (port, seen) = fake(vec![redirect(&format!(
            "http://127.0.0.1:{other_port}/stolen"
        ))]);
        let base = format!("http://127.0.0.1:{port}");
        let account = Connected::new(line!(), &base);
        let answers = perform(Some(&account.store), PROVIDER, &base, &[request()]).unwrap();
        assert_eq!(answers[0].status, 302, "the provider sees the redirect");
        assert!(carries_token(&seen.join().unwrap()[0]));
        assert!(!was_visited(), "the other port was contacted");
    }

    #[test]
    fn a_redirect_decision_follows_only_within_the_first_origin() {
        let url = |text: &str| reqwest::Url::parse(text).unwrap();
        let first = url("https://h:8443/x");
        let one = [first.clone()];
        assert_eq!(hop(&one, &url("https://h:8443/y")), Hop::Follow);
        assert_eq!(hop(&one, &url("http://h:8443/y")), Hop::Stop, "scheme");
        assert_eq!(hop(&one, &url("https://h:8444/y")), Hop::Stop, "port");
        assert_eq!(hop(&one, &url("https://other:8443/y")), Hop::Stop, "host");
        let chain = [
            first.clone(),
            url("https://h:8443/a"),
            url("https://h:8443/b"),
        ];
        assert_eq!(hop(&chain, &url("https://h:8443/c")), Hop::Follow);
        let mut four = vec![first];
        four.extend((0..3).map(|n| url(&format!("https://h:8443/{n}"))));
        assert_eq!(hop(&four, &url("https://h:8443/z")), Hop::TooMany);
        assert_eq!(hop(&four, &url("http://h:8443/z")), Hop::Stop);
        assert_eq!(hop(&[], &url("https://h:8443/z")), Hop::Stop);
    }

    #[test]
    fn a_read_follows_three_redirects_and_not_a_fourth() {
        let hops = |count: usize| {
            let mut script: Vec<String> = (0..count).map(|n| redirect(&format!("/{n}"))).collect();
            script.push(ok());
            let (port, seen) = fake(script);
            let base = format!("http://127.0.0.1:{port}");
            let account = Connected::new(line!(), &base);
            let outcome = perform(Some(&account.store), PROVIDER, &base, &[request()]);
            (outcome, seen)
        };
        let (outcome, seen) = hops(3);
        assert_eq!(outcome.unwrap()[0].status, 200);
        assert!(seen.join().unwrap().iter().all(|head| carries_token(head)));
        let (outcome, seen) = hops(4);
        assert!(outcome.is_err(), "a fourth redirect is an error");
        // The fake was told to answer a fifth request that never came.
        drop(seen);
    }

    #[test]
    fn a_loopback_http_request_bypasses_a_proxy_and_an_https_one_keeps_it() {
        let through = |base: &str, proxy_port: u16| {
            let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{proxy_port}")).unwrap();
            use_proxy_for(
                base,
                reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(3))
                    .proxy(proxy),
            )
            .build()
            .unwrap()
        };

        let (proxy_port, proxy_was_used) = untouched();
        let (port, seen) = fake(vec![ok()]);
        let base = format!("http://127.0.0.1:{port}");
        let response = through(&base, proxy_port)
            .get(format!("{base}/x"))
            .header(reqwest::header::AUTHORIZATION, "Bearer made-up")
            .send()
            .expect("the request went straight to the server");
        assert_eq!(response.status(), 200);
        assert!(seen.join().unwrap()[0].contains("bearer made-up"));
        assert!(!proxy_was_used(), "the proxy was contacted");

        let (proxy_port, proxy_seen) = fake(vec![ok()]);
        let https = "https://127.0.0.1:9";
        let _ = through(https, proxy_port).get(format!("{https}/x")).send();
        let heads = proxy_seen.join().unwrap();
        assert!(heads[0].starts_with("connect "), "{}", heads[0]);
        assert!(!heads[0].contains("authorization"));
    }

    #[test]
    fn only_a_loopback_http_base_drops_proxies() {
        use crate::accounts::is_loopback_http as loopback;
        for yes in [
            "http://127.0.0.1:9",
            "http://localhost",
            "http://[::1]:80/api",
        ] {
            assert!(loopback(yes), "{yes}");
        }
        for no in [
            "https://127.0.0.1:9",
            "https://api.github.com",
            "http://api.example.test",
            "http://127.0.0.2:9",
            "nonsense",
        ] {
            assert!(!loopback(no), "{no}");
        }
    }

    #[test]
    fn a_write_is_not_redirected() {
        let (port, seen) = fake(vec![redirect("/elsewhere")]);
        let base = format!("http://127.0.0.1:{port}");
        let account = Connected::new(line!(), &base);
        let write = WriteRequest {
            path: "/reply".to_owned(),
            body: "{}".to_owned(),
            accept: None,
        };
        let answer = perform_write(Some(&account.store), PROVIDER, &base, &write).unwrap();
        assert_eq!(answer.status, 302);
        assert_eq!(seen.join().unwrap().len(), 1, "no second request was made");
    }

    #[test]
    fn each_provider_sends_its_own_token_and_never_the_others() {
        let (port, seen) = fake(vec![ok(), ok()]);
        let base = format!("http://127.0.0.1:{port}");
        let account = two_accounts(line!(), &base);
        let cases = [
            (PROVIDER, TOKEN, OTHER_TOKEN),
            (OTHER_PROVIDER, OTHER_TOKEN, TOKEN),
        ];
        for (provider, _, _) in cases {
            let answers = perform(Some(&account.store), provider, &base, &[request()]).unwrap();
            assert!(answers[0].authenticated);
        }
        let heads = seen.join().unwrap();
        for ((_, own, other), head) in cases.into_iter().zip(&heads) {
            assert_eq!(authorization(head), Some(format!("bearer {own}").as_str()));
            assert!(!head.contains(other), "another provider's token was sent");
        }
    }

    #[test]
    fn a_write_carries_its_providers_token() {
        let (port, seen) = fake(vec![ok(), ok()]);
        let base = format!("http://127.0.0.1:{port}");
        let account = two_accounts(line!(), &base);
        let cases = [
            (PROVIDER, TOKEN, OTHER_TOKEN),
            (OTHER_PROVIDER, OTHER_TOKEN, TOKEN),
        ];
        for (provider, _, _) in cases {
            let answer = perform_write(Some(&account.store), provider, &base, &a_write()).unwrap();
            assert_eq!(answer.status, 200);
        }
        let heads = seen.join().unwrap();
        for ((_, own, other), head) in cases.into_iter().zip(&heads) {
            assert!(head.starts_with("post /reply "));
            assert_eq!(authorization(head), Some(format!("bearer {own}").as_str()));
            assert!(!head.contains(other), "another provider's token was sent");
        }
    }

    #[test]
    fn a_provider_with_no_account_sends_no_token() {
        let (port, seen) = fake(vec![ok(), ok()]);
        let base = format!("http://127.0.0.1:{port}");
        let account = two_accounts(line!(), &base);
        let answers = perform(Some(&account.store), UNCONNECTED, &base, &[request()]).unwrap();
        assert!(!answers[0].authenticated);
        perform_write(Some(&account.store), UNCONNECTED, &base, &a_write()).unwrap();
        let heads = seen.join().unwrap();
        assert_eq!(heads.len(), 2);
        for head in &heads {
            assert_eq!(authorization(head), None, "a token was sent: {head}");
            assert!(!head.contains(TOKEN) && !head.contains(OTHER_TOKEN));
        }
    }

    fn no_token_in(heads: &[String]) {
        for head in heads {
            assert_eq!(authorization(head), None, "a token was sent: {head}");
            assert!(!head.contains(TOKEN), "the token was sent: {head}");
        }
    }

    #[test]
    fn a_token_is_not_sent_to_another_origin_of_the_same_provider() {
        let (connected_port, connected_seen) = fake(vec![ok(), ok()]);
        let (other_port, other_seen) = fake(vec![ok(), ok()]);
        let connected = format!("http://127.0.0.1:{connected_port}");
        let account = Connected::new(line!(), &connected);
        for base in [
            format!("http://127.0.0.1:{other_port}"),
            format!("http://localhost:{other_port}"),
        ] {
            assert!(!account.store.is_connected(PROVIDER, &base), "{base}");
            if base.contains("127.0.0.1") {
                let answers = perform(Some(&account.store), PROVIDER, &base, &[request()]).unwrap();
                assert!(!answers[0].authenticated);
                perform_write(Some(&account.store), PROVIDER, &base, &a_write()).unwrap();
            }
        }
        no_token_in(&other_seen.join().unwrap());

        let under = format!("{connected}/api/v3");
        assert!(account.store.is_connected(PROVIDER, &under));
        let answers = perform(Some(&account.store), PROVIDER, &under, &[request()]).unwrap();
        assert!(answers[0].authenticated);
        perform_write(Some(&account.store), PROVIDER, &under, &a_write()).unwrap();
        let heads = connected_seen.join().unwrap();
        assert!(heads[0].starts_with("get /api/v3/start "));
        assert!(heads[1].starts_with("post /api/v3/reply "));
        for head in &heads {
            assert_eq!(
                authorization(head),
                Some(format!("bearer {TOKEN}").as_str())
            );
        }
    }

    #[test]
    fn a_token_kept_without_a_recorded_origin_is_not_sent() {
        let (port, seen) = fake(vec![ok(), ok()]);
        let base = format!("http://127.0.0.1:{port}");
        let account = Connected::empty(line!());
        // What an account file held before origins were recorded.
        account.write_file(&format!("{TOKEN}\n"));
        assert!(!account.store.is_connected(PROVIDER, &base));
        let answers = perform(Some(&account.store), PROVIDER, &base, &[request()]).unwrap();
        assert!(!answers[0].authenticated);
        perform_write(Some(&account.store), PROVIDER, &base, &a_write()).unwrap();
        no_token_in(&seen.join().unwrap());
    }

    /// `127.0.0.2` is this computer, but it is not one of the loopback names a
    /// token may be sent to over `http`, so it stands for any `http` address.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_http_address_off_the_loopback_host_gets_no_token() {
        let (port, seen) = fake_at(TcpListener::bind("127.0.0.2:0").unwrap(), vec![ok(), ok()]);
        let base = format!("http://127.0.0.2:{port}");
        let account = Connected::empty(line!());
        assert!(
            account.store.connect(PROVIDER, &base, TOKEN).is_err(),
            "such an address cannot be connected"
        );
        account.write_file(&format!("{base}\n{TOKEN}\n"));
        assert!(!account.store.is_connected(PROVIDER, &base));
        let answers = perform(Some(&account.store), PROVIDER, &base, &[request()]).unwrap();
        assert!(!answers[0].authenticated);
        perform_write(Some(&account.store), PROVIDER, &base, &a_write()).unwrap();
        no_token_in(&seen.join().unwrap());
    }
}
