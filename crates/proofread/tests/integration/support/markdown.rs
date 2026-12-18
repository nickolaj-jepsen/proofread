//! What a finding's words look like once they are drawn as Markdown, and that
//! drawing them reaches nowhere.

use std::net::TcpListener;
use std::sync::Arc;

use gpui_kit::{TestAppContext, Window};
use http_client::{AsyncBody, HttpClient, Response, Url};

pub const WORDS: &str = "**bold** and [a link](https://example.com)";
pub const WORDS_SHOWN: &str = "bold and a link";

/// An HTTP client that connects for real: a request that reaches it dials the
/// address it was asked for, so a listener on that address sees it. The
/// default test client refuses every request and would hide a fetch.
struct Dialing;

impl HttpClient for Dialing {
    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        request: http_client::http::Request<AsyncBody>,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let uri = request.uri().clone();
        let dialed = match (uri.host(), uri.port_u16()) {
            (Some(host), Some(port)) => std::net::TcpStream::connect((host, port)).is_ok(),
            _ => false,
        };
        Box::pin(async move { Err(anyhow::anyhow!("not served ({uri}, dialed: {dialed})")) })
    }
}

/// A listener on a free local port, and an HTTP client for the app that dials
/// whatever it is asked to fetch. Call before the window opens.
pub fn watch_for_fetches(cx: &mut TestAppContext) -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
    listener
        .set_nonblocking(true)
        .expect("a listener that does not wait");
    cx.update(|cx| cx.set_http_client(Arc::new(Dialing)));
    listener
}

pub fn words_with_image(listener: &TcpListener) -> String {
    let port = listener
        .local_addr()
        .expect("the listener's address")
        .port();
    format!("{WORDS} ![x](http://127.0.0.1:{port}/x.png)")
}

/// Whether anything connected, after the work the window has queued is done.
pub fn was_dialed(listener: &TcpListener) -> bool {
    std::thread::sleep(std::time::Duration::from_millis(300));
    listener.accept().is_ok()
}

/// The text the Kit painted in the last frame under the element `id`.
pub fn painted_under(window: &Window, id: &str) -> Vec<String> {
    gpui_kit::base::test_support::texts(window)
        .into_iter()
        .filter(|text| {
            text.path().iter().any(|part| match part {
                gpui_kit::ElementId::Name(name) => name.as_ref() == id,
                _ => false,
            })
        })
        .map(|text| text.text().to_owned())
        .collect()
}

/// How many underlines were painted inside the element `id`.
pub fn underlines_in(window: &Window, id: &str) -> usize {
    use gpui_kit::test::TestWindowExt as _;
    let scale = window.scale_factor();
    let area = window.find(id.to_owned()).bounds();
    window
        .painted_underlines()
        .into_iter()
        .filter(|underline| {
            let left = underline.bounds.origin.x.0 / scale;
            let top = underline.bounds.origin.y.0 / scale;
            left >= f32::from(area.left())
                && left <= f32::from(area.right())
                && top >= f32::from(area.top())
                && top <= f32::from(area.bottom())
        })
        .count()
}
