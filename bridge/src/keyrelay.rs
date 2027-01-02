//! **THE KEY RELAY: a child that bills an API key never holds the key.**
//!
//! Some agent CLIs hand their whole environment to everything they start. Measured on
//! Antigravity CLI 1.6.7: `GEMINI_API_KEY` reaches the model's shell, every hook and every MCP
//! server, and the CLI has no setting that keeps it out. So the child is not given the key. It
//! gets a random token that is worth nothing off this host, and a base URL on loopback where
//! this module listens. The relay checks the token, puts the real credential on the request
//! and passes the bytes through in both directions.
//!
//! What that buys:
//!
//!   * the key is in this process and on the TLS connection to the provider, and nowhere a
//!     child, its shell or its MCP servers can read;
//!   * a token dies with its turn ([`RelayLease`] drops), so a leaked one is worth nothing;
//!   * a token reaches one provider host and only the calls a [`RelayRoute`] names, so it is
//!     not a general way out to the network.
//!
//! Nothing here is about one CLI except the route: [`RelayRoute`] names the provider root, the
//! header that carries the credential and the function that maps a request path. A second
//! harness with the same problem adds a route, not a relay.
//!
//! **IT RUNS ON ITS OWN THREAD WITH ITS OWN RUNTIME.** `build_turn` is synchronous and is also
//! called by the Studio runner, the containment battery and plain `#[test]`s, none of which can
//! promise a runtime that outlives the child. The listener is bound the first time a lease is
//! taken and lives as long as the process.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use crate::MutexExt;

/// The largest request body the relay takes. A turn's images travel inline in the request, so
/// this is far above any prompt; it exists so a runaway child cannot grow the bridge.
const MAX_REQUEST_BYTES: usize = 256 * 1024 * 1024;

/// How long the provider may send nothing on an open response before the relay gives up. A
/// model that thinks for minutes streams nothing meanwhile, so this is long: it catches a dead
/// connection and is not an estimate of a turn.
const UPSTREAM_SILENCE: Duration = Duration::from_secs(30 * 60);

/// Where a token's requests go and which ones it may make.
#[derive(Clone)]
pub struct RelayRoute {
    /// Scheme and host (and port) of the provider, with no trailing slash.
    pub origin: String,
    /// The request header that carries the credential, both from the child and to the provider.
    pub key_header: &'static str,
    /// Map the child's request path to the provider's, or `None` to refuse it.
    pub map_path: fn(&str) -> Option<String>,
}

struct Entry {
    lease: u64,
    route: RelayRoute,
    key: String,
}

#[derive(Default)]
struct Shared {
    entries: Mutex<HashMap<String, Entry>>,
    next: std::sync::atomic::AtomicU64,
}

/// The listener, one per process.
pub struct KeyRelay {
    base: String,
    shared: Arc<Shared>,
}

/// One child's right to use a key, for as long as this value lives.
///
/// Debug prints no token: a lease ends up in error paths and a log is a file.
pub struct RelayLease {
    shared: Arc<Shared>,
    id: u64,
    /// What the child is given in place of the key.
    pub token: String,
    /// The loopback base URL the child is pointed at.
    pub base_url: String,
}

impl std::fmt::Debug for RelayLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RelayLease({})", self.base_url)
    }
}

impl Drop for RelayLease {
    fn drop(&mut self) {
        let mut g = self.shared.entries.lock_ok();
        if g.get(&self.token).is_some_and(|e| e.lease == self.id) {
            g.remove(&self.token);
        }
    }
}

impl KeyRelay {
    /// This process's relay, started on first use.
    pub fn global() -> Result<&'static KeyRelay, String> {
        static RELAY: OnceLock<Result<KeyRelay, String>> = OnceLock::new();
        RELAY
            .get_or_init(|| KeyRelay::start().map_err(|e| e.to_string()))
            .as_ref()
            .map_err(Clone::clone)
    }

    fn start() -> std::io::Result<KeyRelay> {
        // Loopback only, on a port the OS picks: nothing off this host can reach it.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let base = format!("http://{}", listener.local_addr()?);
        let shared = Arc::new(Shared::default());
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(60))
            .read_timeout(UPSTREAM_SILENCE)
            .build()
            .map_err(std::io::Error::other)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("key-relay")
            .enable_all()
            .build()?;
        let app = axum::Router::new()
            .fallback(relay)
            .with_state((shared.clone(), client));
        std::thread::Builder::new()
            .name("key-relay".to_string())
            .spawn(move || {
                runtime.block_on(async move {
                    match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => {
                            if let Err(e) = axum::serve(l, app).await {
                                eprintln!("jesse-bridge: key relay stopped: {e}");
                            }
                        }
                        Err(e) => eprintln!("jesse-bridge: key relay could not listen: {e}"),
                    }
                })
            })?;
        Ok(KeyRelay { base, shared })
    }

    /// Lend `key` to one child under `route`.
    pub fn lend(&self, route: RelayRoute, key: &str) -> RelayLease {
        let id = self
            .shared
            .next
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let token = format!("jesse-relay-{}", uuid::Uuid::new_v4());
        self.shared.entries.lock_ok().insert(
            token.clone(),
            Entry {
                lease: id,
                route,
                key: key.to_string(),
            },
        );
        RelayLease {
            shared: self.shared.clone(),
            id,
            token,
            base_url: self.base.clone(),
        }
    }
}

/// The names of the tools each token's requests offered the model, for the containment battery: the
/// only account of a child's tools that does not come from the child. `None` when the token made
/// no request.
#[cfg(feature = "containment-probe")]
pub fn offered_tools(token: &str) -> Option<Vec<String>> {
    OFFERED.lock_ok().get(token).cloned()
}

#[cfg(feature = "containment-probe")]
static OFFERED: std::sync::LazyLock<Mutex<HashMap<String, Vec<String>>>> =
    std::sync::LazyLock::new(Mutex::default);

#[cfg(feature = "containment-probe")]
fn note_offered(token: &str, body: &[u8]) {
    let doc: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let mut g = OFFERED.lock_ok();
    let seen = g.entry(token.to_string()).or_default();
    for t in list(&doc["tools"]) {
        for f in list(&t["functionDeclarations"]) {
            let name = f["name"].as_str().unwrap_or("unnamed").to_string();
            if !seen.contains(&name) {
                seen.push(name);
            }
        }
        // A tool the provider runs itself (search, code execution) has no declaration.
        for k in t.as_object().into_iter().flat_map(|o| o.keys()) {
            if k != "functionDeclarations" && !seen.contains(k) {
                seen.push(k.clone());
            }
        }
    }
}

/// Headers that describe one hop and must not be copied onto the next.
fn is_hop_header(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "host"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "accept-encoding"
    )
}

fn refuse(status: StatusCode, why: &str) -> Response {
    (
        status,
        axum::Json(serde_json::json!({
            "error": { "code": status.as_u16(), "message": format!("jesse key relay: {why}"), "status": "PERMISSION_DENIED" }
        })),
    )
        .into_response()
}

async fn relay(
    State((shared, client)): State<(Arc<Shared>, reqwest::Client)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    // The token arrives in whichever header its own route names, so every header value is a
    // candidate and the match is on the entry.
    let found = {
        let g = shared.entries.lock_ok();
        parts.headers.iter().find_map(|(name, value)| {
            let e = g.get(value.to_str().ok()?)?;
            (name.as_str() == e.route.key_header).then(|| (e.route.clone(), e.key.clone()))
        })
    };
    let Some((route, key)) = found else {
        return refuse(StatusCode::FORBIDDEN, "this token is not in use");
    };
    let Some(path) = (route.map_path)(parts.uri.path()) else {
        return refuse(
            StatusCode::NOT_FOUND,
            "this call is not one the turn may make",
        );
    };
    let query = parts
        .uri
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let bytes = match axum::body::to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return refuse(
                StatusCode::PAYLOAD_TOO_LARGE,
                "the request body is too large",
            )
        }
    };
    #[cfg(feature = "containment-probe")]
    if let Some(t) = parts.headers.get(route.key_header) {
        note_offered(t.to_str().unwrap_or_default(), &bytes);
    }
    let mut headers = HeaderMap::new();
    for (n, v) in &parts.headers {
        if !is_hop_header(n) && n.as_str() != route.key_header {
            headers.append(n.clone(), v.clone());
        }
    }
    let Ok(mut key_value) = axum::http::HeaderValue::from_str(&key) else {
        return refuse(
            StatusCode::BAD_GATEWAY,
            "the configured key is not a header value",
        );
    };
    key_value.set_sensitive(true);
    headers.insert(HeaderName::from_static(route.key_header), key_value);

    let sent = client
        .request(parts.method, format!("{}{path}{query}", route.origin))
        .headers(headers)
        .body(bytes)
        .send()
        .await;
    let mut upstream = match sent {
        Ok(r) => r,
        // `without_url`: a URL may carry a query the log should not.
        Err(e) => {
            return refuse(
                StatusCode::BAD_GATEWAY,
                &format!("the provider could not be reached ({})", e.without_url()),
            )
        }
    };
    let mut out = Response::builder().status(upstream.status());
    for (n, v) in upstream.headers() {
        if !is_hop_header(n) {
            out = out.header(n, v);
        }
    }
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let item = match upstream.chunk().await {
                Ok(Some(b)) => Ok(b),
                Ok(None) => break,
                Err(e) => Err(std::io::Error::other(e.without_url())),
            };
            let end = item.is_err();
            // A closed receiver is a child that went away: stop reading what nobody wants.
            if tx.send(item).await.is_err() || end {
                break;
            }
        }
    });
    out.body(Body::from_stream(Chunks(rx)))
        .unwrap_or_else(|_| refuse(StatusCode::BAD_GATEWAY, "unreadable provider response"))
}

struct Chunks(tokio::sync::mpsc::Receiver<std::io::Result<axum::body::Bytes>>);

impl futures_core::Stream for Chunks {
    type Item = std::io::Result<axum::body::Bytes>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn upstream() -> (String, Arc<Mutex<Vec<(String, HeaderMap)>>>) {
        let seen: Arc<Mutex<Vec<(String, HeaderMap)>>> = Arc::default();
        let s = seen.clone();
        let app = axum::Router::new().fallback(move |req: Request| {
            let s = s.clone();
            async move {
                s.lock_ok()
                    .push((req.uri().to_string(), req.headers().clone()));
                "pong"
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        (base, seen)
    }

    fn only_ping(path: &str) -> Option<String> {
        (path == "/v1/ping").then(|| "/real/ping".to_string())
    }

    #[tokio::test]
    async fn the_provider_sees_the_key_and_the_child_only_ever_holds_a_token() {
        let (origin, seen) = upstream().await;
        let lease = KeyRelay::global().unwrap().lend(
            RelayRoute {
                origin,
                key_header: "x-goog-api-key",
                map_path: only_ping,
            },
            "the-real-key",
        );
        assert!(!lease.token.contains("the-real-key"));
        assert!(!format!("{lease:?}").contains(&lease.token));
        let c = reqwest::Client::new();
        let call = |path: &str, token: &str| {
            c.post(format!("{}{path}", lease.base_url))
                .header("x-goog-api-key", token)
                .body("hi")
                .send()
        };
        let r = call("/v1/ping?alt=sse", &lease.token).await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.text().await.unwrap(), "pong");
        {
            let seen = seen.lock_ok();
            assert_eq!(seen[0].0, "/real/ping?alt=sse");
            assert_eq!(seen[0].1["x-goog-api-key"], "the-real-key");
        }
        // A path the route does not name, and a token nobody lent, reach nothing.
        assert_eq!(call("/v1/files", &lease.token).await.unwrap().status(), 404);
        assert_eq!(call("/v1/ping", "guess").await.unwrap().status(), 403);
        assert_eq!(seen.lock_ok().len(), 1);

        let (base, token) = (lease.base_url.clone(), lease.token.clone());
        drop(lease);
        let r = c
            .post(format!("{base}/v1/ping"))
            .header("x-goog-api-key", token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403, "a token must die with its lease");
        assert_eq!(seen.lock_ok().len(), 1);
    }
}
