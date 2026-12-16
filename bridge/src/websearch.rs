//! `search`: one `web_search` tool for every bridge turn, answered by the first of three paid
//! search APIs that can answer.
//!
//! # Why this exists
//!
//! Bridge turns relied on the harness's built in web search, and on some days it returned a
//! model's "unable to search" text instead of results. A blind test on 2026-12-16 compared three
//! search APIs on 40 real queries (24 Italian, 16 English): mean relevance out of 3 was Exa 2.27,
//! Brave 2.16, Parallel 2.10, at list prices per 1,000 calls of $7, $5 and $1. The owner kept all
//! three, in a fixed order.
//!
//! # The order, and when Brave is reached
//!
//! Exa, then Parallel, then Brave. A call goes to the first provider that has a key, is not
//! cooling down and has not reached its daily cap. It moves to the next on a timeout, a
//! connection error, HTTP 429 or 5xx, HTTP 401 or 403 (logged as a misconfigured key), an
//! unreadable body, or zero results. Any other 4xx is a request this side got wrong, so it is
//! returned as the error and nothing further is tried. There is no fan out, no round robin and no
//! merging: one provider answers, and the answer says which one and why any before it did not.
//!
//! The order is decided by [`decide_provider`] (may this provider be tried at all) and [`judge_attempt`] (what
//! does this attempt's outcome mean), both pure. [`SearchClient::search`] is the thin loop over
//! them.
//!
//! # Keys
//!
//! Read once at startup: an environment variable when set, else the login Keychain through
//! `/usr/bin/security`, behind [`SearchKeySource`] so tests never touch a real Keychain. Each key is
//! held in [`ApiKey`], whose `Debug` prints nothing, and read back only to set one request
//! header. No log line, error or tool result carries a key or a provider's raw response body.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::Instant;

use crate::ApiKey;

// ---------------------------------------------------------------------------------------
// Names and defaults
// ---------------------------------------------------------------------------------------

/// The server's name in every MCP config.
pub const SEARCH_SERVER: &str = "search";
/// Its one tool.
pub const WEB_SEARCH_TOOL: &str = "web_search";
/// The Keychain service the three keys are stored under, overridable with
/// `JESSE_SEARCH_KEYCHAIN_SERVICE`.
pub const DEFAULT_SEARCH_KEYCHAIN_SERVICE: &str = "jesse-search-bakeoff";
/// Per request timeout, overridable with `JESSE_SEARCH_HTTP_TIMEOUT_SECS`.
pub const DEFAULT_SEARCH_HTTP_TIMEOUT_SECS: u64 = 10;
/// Per provider calls per UTC day, overridable with `JESSE_SEARCH_MAX_CALLS_PER_DAY`.
pub const DEFAULT_SEARCH_MAX_CALLS_PER_DAY: u32 = 500;
/// How long a provider is skipped after a 429 or two failures in a row.
pub const SEARCH_COOLDOWN: Duration = Duration::from_secs(60);
/// Failures in a row that start a cooldown.
pub const SEARCH_FAILURES_BEFORE_COOLDOWN: u32 = 2;
/// The longest snippet a result carries, in characters.
pub const SNIPPET_MAX_CHARS: usize = 500;
/// The cap on Exa's highlight text per result, and Parallel's excerpt budget per result.
pub const HIGHLIGHT_MAX_CHARS: usize = 1000;
/// Results when the caller names no count, and the most it may ask for.
pub const DEFAULT_SEARCH_COUNT: usize = 5;
pub const MAX_SEARCH_COUNT: usize = 10;
/// The ledger's filename inside the bridge's state directory.
pub const SEARCH_LEDGER_FILE: &str = "search-calls.log";
/// Rewrite the ledger, keeping only today's lines, once it holds this many.
const SEARCH_LEDGER_REWRITE_LINES: usize = 5_000;
/// What the tool answers when no provider has a key.
pub const NO_SEARCH_PROVIDER: &str = "no search provider is configured";

/// Every `JESSE_SEARCH_*` name the server reads. The `search` row in `mcpservers.rs` forwards
/// each of these (and `JESSE_STATE_DIR`, for the ledger) to a Codex child; Claude Code's
/// children inherit them.
pub const SEARCH_ENV_NAMES: &[&str] = &[
    "JESSE_SEARCH_EXA_API_KEY",
    "JESSE_SEARCH_PARALLEL_API_KEY",
    "JESSE_SEARCH_BRAVE_API_KEY",
    "JESSE_SEARCH_EXA_BASE_URL",
    "JESSE_SEARCH_PARALLEL_BASE_URL",
    "JESSE_SEARCH_BRAVE_BASE_URL",
    "JESSE_SEARCH_KEYCHAIN_SERVICE",
    "JESSE_SEARCH_HTTP_TIMEOUT_SECS",
    "JESSE_SEARCH_MAX_CALLS_PER_DAY",
];

// ---------------------------------------------------------------------------------------
// Providers
// ---------------------------------------------------------------------------------------

/// The three providers, in the one order they are ever tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchProvider {
    Exa,
    Parallel,
    Brave,
}

impl SearchProvider {
    /// The fixed order. Brave is last so it sees the least traffic.
    pub const ORDER: [SearchProvider; 3] = [
        SearchProvider::Exa,
        SearchProvider::Parallel,
        SearchProvider::Brave,
    ];

    /// The value of the envelope's `provider` field, the Keychain account, and the name in
    /// every log line and error.
    pub fn label(self) -> &'static str {
        match self {
            SearchProvider::Exa => "exa",
            SearchProvider::Parallel => "parallel",
            SearchProvider::Brave => "brave",
        }
    }

    fn key_env(self) -> &'static str {
        match self {
            SearchProvider::Exa => "JESSE_SEARCH_EXA_API_KEY",
            SearchProvider::Parallel => "JESSE_SEARCH_PARALLEL_API_KEY",
            SearchProvider::Brave => "JESSE_SEARCH_BRAVE_API_KEY",
        }
    }

    fn base_url_env(self) -> &'static str {
        match self {
            SearchProvider::Exa => "JESSE_SEARCH_EXA_BASE_URL",
            SearchProvider::Parallel => "JESSE_SEARCH_PARALLEL_BASE_URL",
            SearchProvider::Brave => "JESSE_SEARCH_BRAVE_BASE_URL",
        }
    }

    /// Scheme and host, no trailing slash. [`SearchProvider::path`] is appended.
    pub fn default_base_url(self) -> &'static str {
        match self {
            SearchProvider::Exa => "https://api.exa.ai",
            SearchProvider::Parallel => "https://api.parallel.ai",
            SearchProvider::Brave => "https://api.search.brave.com",
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            SearchProvider::Exa => "/search",
            SearchProvider::Parallel => "/v1/search",
            SearchProvider::Brave => "/res/v1/web/search",
        }
    }
}

// ---------------------------------------------------------------------------------------
// Keys and configuration
// ---------------------------------------------------------------------------------------

/// Where a key is looked up when no environment variable names it.
pub trait SearchKeySource: Send + Sync {
    /// The password stored under `service` and `account`, or `None`.
    fn find(&self, service: &str, account: &str) -> Option<String>;
}

/// The login Keychain, read through `/usr/bin/security find-generic-password -w`. Its stderr is
/// discarded and only a zero exit with a non blank line counts as a key.
pub struct KeychainSearchKeys;

impl SearchKeySource for KeychainSearchKeys {
    fn find(&self, service: &str, account: &str) -> Option<String> {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let key = String::from_utf8(out.stdout).ok()?;
        let key = key.trim_end_matches(['\n', '\r']).to_string();
        (!key.trim().is_empty()).then_some(key)
    }
}

/// Where one provider's key came from, for the startup log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKeyOrigin {
    Environment,
    Keychain,
    Missing,
}

/// One provider's setup.
#[derive(Clone, Debug)]
pub struct SearchProviderConfig {
    pub provider: SearchProvider,
    pub key: Option<ApiKey>,
    pub origin: SearchKeyOrigin,
    /// Scheme and host with no trailing slash.
    pub base_url: String,
}

/// Everything the server needs, read once at startup.
#[derive(Clone, Debug)]
pub struct SearchConfig {
    /// In [`SearchProvider::ORDER`].
    pub providers: Vec<SearchProviderConfig>,
    pub http_timeout: Duration,
    pub max_calls_per_day: u32,
    /// `None` when no state directory resolves, which skips every provider: a call that cannot
    /// be counted is not made.
    pub ledger: Option<PathBuf>,
}

impl SearchConfig {
    /// The process environment and the login Keychain.
    pub fn from_env() -> Self {
        Self::from_sources(&env_non_empty, &KeychainSearchKeys)
    }

    /// The same, from an injected environment and key source.
    pub fn from_sources(env: &dyn Fn(&str) -> Option<String>, keys: &dyn SearchKeySource) -> Self {
        todo!()
    }

    /// One line naming where each provider's key came from, never the key.
    pub fn key_report(&self) -> String {
        todo!()
    }

    pub fn has_any_key(&self) -> bool {
        self.providers.iter().any(|p| p.key.is_some())
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

// ---------------------------------------------------------------------------------------
// The daily cap
// ---------------------------------------------------------------------------------------

/// Calls per provider per UTC day, one line per call, in a file under the state directory so
/// the count survives the per turn process. Like the places spend ledger it fails closed: a
/// ledger that cannot be read or written skips the provider rather than spending uncounted.
pub struct SearchLedger {
    path: Option<PathBuf>,
    cap: u32,
    gate: std::sync::Mutex<()>,
}

impl SearchLedger {
    pub fn new(path: Option<PathBuf>, cap: u32) -> Self {
        Self {
            path,
            cap,
            gate: std::sync::Mutex::new(()),
        }
    }

    /// Count this call against `provider` on `day`, or say why it may not be made.
    pub fn reserve(&self, provider: SearchProvider, day: NaiveDate) -> Result<u32, SearchSkip> {
        todo!()
    }
}

// ---------------------------------------------------------------------------------------
// The decision
// ---------------------------------------------------------------------------------------

/// Why a provider was not tried, or why its attempt did not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchSkip {
    NoKey,
    CoolingDown,
    Capped { cap: u32 },
    LedgerUnusable,
    TimedOut { secs: u64 },
    Unreachable,
    RateLimited,
    KeyRejected { status: u16 },
    ServerError { status: u16 },
    NoResults,
    Unreadable,
}

impl SearchSkip {
    /// Plain words, never a body and never a key.
    pub fn describe(&self) -> String {
        todo!()
    }
}

/// What one provider looks like at the moment a call reaches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchCandidate {
    pub has_key: bool,
    pub cooling_down: bool,
}

/// May this provider be tried? `None` means yes. The cap is checked after this, when the call
/// is counted, so a provider that is skipped here is never counted.
pub fn decide_provider(c: SearchCandidate) -> Option<SearchSkip> {
    todo!()
}

/// What one attempt came back as.
#[derive(Clone, Debug)]
pub enum SearchAttempt {
    Results(Vec<SearchResult>),
    TimedOut,
    Unreachable,
    Status(u16),
    Unreadable,
}

/// What an attempt means for the chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchVerdict {
    /// This provider answers.
    Answer,
    /// Try the next one. `failure` counts toward a cooldown; `cool_now` starts one at once.
    FallThrough {
        reason: SearchSkip,
        failure: bool,
        cool_now: bool,
    },
    /// A request this side got wrong. Nothing further is tried.
    Stop { status: u16 },
}

/// Judge one attempt. `timeout_secs` only fills in the words of a timeout.
pub fn judge_attempt(a: &SearchAttempt, timeout_secs: u64) -> SearchVerdict {
    todo!()
}

/// Failures in a row and the end of any cooldown, per provider, in memory only.
#[derive(Default)]
pub struct SearchHealth {
    per: HashMap<SearchProvider, (u32, Option<Instant>)>,
}

impl SearchHealth {
    pub fn cooling_down(&mut self, p: SearchProvider, now: Instant) -> bool {
        todo!()
    }

    pub fn record(&mut self, p: SearchProvider, v: &SearchVerdict, now: Instant) {
        todo!()
    }
}

// ---------------------------------------------------------------------------------------
// Requests and results
// ---------------------------------------------------------------------------------------

/// One call's arguments, validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRequest {
    pub query: String,
    pub count: usize,
    /// Two uppercase ASCII letters.
    pub country: Option<String>,
    pub fresh_days: Option<u32>,
}

impl SearchRequest {
    pub fn from_args(args: &Value) -> Result<Self, String> {
        todo!()
    }
}

/// One result in the common shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    /// `YYYY-MM-DD`.
    pub published: Option<String>,
}

impl SearchResult {
    pub fn to_json(&self) -> Value {
        json!({
            "title": self.title,
            "url": self.url,
            "snippet": self.snippet,
            "published": self.published,
        })
    }
}

/// Tags removed, the common entities decoded, whitespace collapsed, at most
/// [`SNIPPET_MAX_CHARS`] characters.
pub fn clean_snippet(raw: &str) -> String {
    todo!()
}

/// The `YYYY-MM-DD` at the front of a provider's date, or `None`.
pub fn published_day(raw: Option<&str>) -> Option<String> {
    todo!()
}

/// Exa's request body.
pub fn exa_body(req: &SearchRequest, today: NaiveDate) -> Value {
    todo!()
}

/// Parallel's request body.
pub fn parallel_body(req: &SearchRequest, today: NaiveDate) -> Value {
    todo!()
}

/// Brave's query string.
pub fn brave_query(req: &SearchRequest, today: NaiveDate) -> Vec<(String, String)> {
    todo!()
}

/// A provider's response body in the common shape, or `None` when it does not read as one.
pub fn parse_search_results(p: SearchProvider, body: &Value, count: usize) -> Option<Vec<SearchResult>> {
    todo!()
}

// ---------------------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------------------

pub type SearchFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Sends one request to one provider. The HTTP one is [`HttpSearchTransport`]; tests of the
/// chain alone use a fake.
pub trait SearchTransport: Send + Sync {
    fn send<'a>(
        &'a self,
        provider: &'a SearchProviderConfig,
        req: &'a SearchRequest,
        today: NaiveDate,
    ) -> SearchFuture<'a, SearchAttempt>;
}

pub struct HttpSearchTransport {
    http: reqwest::Client,
}

impl HttpSearchTransport {
    pub fn new(timeout: Duration) -> Result<Self, String> {
        todo!()
    }
}

impl SearchTransport for HttpSearchTransport {
    fn send<'a>(
        &'a self,
        provider: &'a SearchProviderConfig,
        req: &'a SearchRequest,
        today: NaiveDate,
    ) -> SearchFuture<'a, SearchAttempt> {
        todo!()
    }
}

// ---------------------------------------------------------------------------------------
// The client
// ---------------------------------------------------------------------------------------

pub type SearchLog = Arc<dyn Fn(&str) + Send + Sync>;
pub type SearchToday = Arc<dyn Fn() -> NaiveDate + Send + Sync>;

pub struct SearchClient {
    cfg: SearchConfig,
    transport: Arc<dyn SearchTransport>,
    ledger: SearchLedger,
    health: tokio::sync::Mutex<SearchHealth>,
    log: SearchLog,
    today: SearchToday,
}

impl SearchClient {
    /// HTTP, stderr, and today's UTC date.
    pub fn new(cfg: SearchConfig) -> Result<Self, String> {
        let transport = Arc::new(HttpSearchTransport::new(cfg.http_timeout)?);
        Ok(Self::with_parts(
            cfg,
            transport,
            Arc::new(|line: &str| eprintln!("{line}")),
            Arc::new(|| chrono::Utc::now().date_naive()),
        ))
    }

    pub fn with_parts(
        cfg: SearchConfig,
        transport: Arc<dyn SearchTransport>,
        log: SearchLog,
        today: SearchToday,
    ) -> Self {
        let ledger = SearchLedger::new(cfg.ledger.clone(), cfg.max_calls_per_day);
        Self {
            cfg,
            transport,
            ledger,
            health: tokio::sync::Mutex::new(SearchHealth::default()),
            log,
            today,
        }
    }

    /// Log, once, where each key came from.
    pub fn log_key_sources(&self) {
        (self.log)(&self.cfg.key_report());
    }

    /// One `web_search` call: the envelope, or one plain error.
    pub async fn search(&self, args: &Value) -> Result<Value, String> {
        todo!()
    }
}

// ---------------------------------------------------------------------------------------
// MCP over stdio
// ---------------------------------------------------------------------------------------

/// The MCP protocol version answered when a client names none.
const FALLBACK_PROTOCOL_VERSION: &str = "2024-11-05";

pub fn web_search_description() -> &'static str {
    "Search the web. Use it for current facts, news, prices, opening hours, schedules, recent \
     events, or anything that may have changed since your training. Returns up to 10 results, \
     each with a title, URL, a short snippet and a publication date when known, plus which \
     search provider answered. Cite the URLs you use, and fetch a page before quoting it: a \
     snippet is a hint, not a source. Set `country` to a two letter code (`IT` for Italy) for \
     local results, and `fresh_days` to prefer recent pages."
}

pub fn web_search_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "What to search for, in the language the results should be in."},
            "count": {"type": "integer", "minimum": 1, "maximum": MAX_SEARCH_COUNT, "default": DEFAULT_SEARCH_COUNT, "description": "How many results, 1 to 10."},
            "country": {"type": "string", "description": "Optional two letter country code, for example IT."},
            "fresh_days": {"type": "integer", "minimum": 1, "description": "Optional: only pages published in the last this many days, where the provider supports it."}
        },
        "required": ["query"],
        "additionalProperties": false
    })
}

/// The advertised tools: exactly one.
pub fn search_tool_list() -> Vec<Value> {
    vec![json!({
        "name": WEB_SEARCH_TOOL,
        "description": web_search_description(),
        "inputSchema": web_search_input_schema(),
    })]
}

/// One JSON RPC line in, at most one line out. `None` for a notification.
pub async fn handle_search_mcp_line(client: &SearchClient, line: &str) -> Option<Value> {
    todo!()
}

/// Serve MCP until the reader closes.
pub async fn serve_search_mcp<R, W>(client: &SearchClient, reader: R, mut writer: W)
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = reader.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Some(resp) = handle_search_mcp_line(client, &line).await else {
            continue;
        };
        let mut s = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
        s.push('\n');
        if writer.write_all(s.as_bytes()).await.is_err() || writer.flush().await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
