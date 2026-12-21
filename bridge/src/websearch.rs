//! `search`: the `web_search` tool, answered by the first of three paid search APIs that can
//! answer.
//!
//! It is in the main MCP set, so every main turn on Claude Code and Codex loads the server, and
//! `direct` reaches it through the gateway. The tool is granted at the `write` level only, like
//! `places`; a `read` turn loads the server with no tool enabled. Why these three providers, and
//! the prices, are in `SECURITY.md` and the 0.258.0 changelog entry.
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
//! A call may set `provider` to `exa`, `parallel` or `brave` to ask that one alone (`auto`, the
//! default, is the order above). A named provider is tried through its cooldown but not past a
//! missing key or its daily cap, and whatever stops it is the error: nothing falls through.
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
/// The largest response body read from a provider. A bigger one is judged unreadable.
pub const SEARCH_RESPONSE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// The longest query accepted, in characters.
pub const MAX_SEARCH_QUERY_CHARS: usize = 1_000;
/// The values `provider` takes, in the order the schema lists them.
pub const SEARCH_PROVIDER_CHOICES: [&str; 4] = ["auto", "exa", "parallel", "brave"];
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

    /// The provider a `web_search` call names, or `None` for `auto`. Case insensitive; anything
    /// else is refused with the four values.
    pub fn from_choice(s: &str) -> Result<Option<SearchProvider>, String> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("auto") {
            return Ok(None);
        }
        match SearchProvider::ORDER
            .into_iter()
            .find(|p| s.eq_ignore_ascii_case(p.label()))
        {
            Some(p) => Ok(Some(p)),
            None => Err(format!(
                "`provider` must be one of {}",
                SEARCH_PROVIDER_CHOICES.map(|c| format!("`{c}`")).join(", ")
            )),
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
    /// Found, but not usable as a request header (a stray control character, say), so the
    /// provider is skipped as if it had none rather than failing every call as unreachable.
    Malformed,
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
    ///
    /// For each provider an environment variable, when set, wins and the Keychain is not asked.
    /// A key found in neither place leaves that provider out of every call.
    pub fn from_sources(env: &dyn Fn(&str) -> Option<String>, keys: &dyn SearchKeySource) -> Self {
        let env = |k: &str| env(k).filter(|v| !v.trim().is_empty());
        let service = env("JESSE_SEARCH_KEYCHAIN_SERVICE")
            .unwrap_or_else(|| DEFAULT_SEARCH_KEYCHAIN_SERVICE.to_string());
        let providers = SearchProvider::ORDER
            .into_iter()
            .map(|p| {
                let (key, origin) = match env(p.key_env()) {
                    Some(k) => (Some(ApiKey::new(k.trim())), SearchKeyOrigin::Environment),
                    None => match keys.find(&service, p.label()) {
                        Some(k) => (Some(ApiKey::new(k.trim())), SearchKeyOrigin::Keychain),
                        None => (None, SearchKeyOrigin::Missing),
                    },
                };
                // A key no header can carry is dropped here, before any call: otherwise it would
                // spend a ledger slot and read as "could not be reached" on every call.
                let (key, origin) = match key {
                    Some(k) if reqwest::header::HeaderValue::from_str(k.expose()).is_err() => {
                        (None, SearchKeyOrigin::Malformed)
                    }
                    other => (other, origin),
                };
                SearchProviderConfig {
                    provider: p,
                    key,
                    origin,
                    base_url: env(p.base_url_env())
                        .map(|s| s.trim_end_matches('/').to_string())
                        .unwrap_or_else(|| p.default_base_url().to_string()),
                }
            })
            .collect();
        let ledger = env("JESSE_STATE_DIR")
            .or_else(|| env("HOME").map(|h| format!("{h}/.jesse-bridge")))
            .map(|d| PathBuf::from(d).join(SEARCH_LEDGER_FILE));
        Self {
            providers,
            http_timeout: Duration::from_secs(
                env("JESSE_SEARCH_HTTP_TIMEOUT_SECS")
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(DEFAULT_SEARCH_HTTP_TIMEOUT_SECS),
            ),
            max_calls_per_day: env("JESSE_SEARCH_MAX_CALLS_PER_DAY")
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(DEFAULT_SEARCH_MAX_CALLS_PER_DAY),
            ledger,
        }
    }

    /// One line naming where each provider's key came from, never the key.
    pub fn key_report(&self) -> String {
        let parts: Vec<String> = self
            .providers
            .iter()
            .map(|p| match p.origin {
                SearchKeyOrigin::Environment => {
                    format!("{} key from the environment", p.provider.label())
                }
                SearchKeyOrigin::Keychain => {
                    format!("{} key from the keychain", p.provider.label())
                }
                SearchKeyOrigin::Missing => format!("{} key missing", p.provider.label()),
                SearchKeyOrigin::Malformed => format!(
                    "{} key malformed (it cannot be sent as a header), so it is skipped",
                    p.provider.label()
                ),
            })
            .collect();
        format!("jesse-search-mcp: {}", parts.join(", "))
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
    ///
    /// The line is written BEFORE the request goes out: a request that reaches a provider may be
    /// billed whatever comes back. A line whose day does not parse counts against every
    /// provider today, so a damaged ledger never reads as "nothing spent"; it is rewritten as a
    /// dated `*` line, which counts against every provider on that day only, so it ages out
    /// tomorrow instead of counting forever.
    pub fn reserve(&self, provider: SearchProvider, day: NaiveDate) -> Result<u32, SearchSkip> {
        let _gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.path.as_ref().ok_or(SearchSkip::LedgerUnusable)?;
        // Every turn runs its own server process, and two turns can search at once. The read,
        // the cap check and the write happen under an exclusive lock on a sibling file, so two
        // processes can neither both take the last slot nor drop each other's lines when one
        // rewrites the ledger. The lock is on a separate file because a rewrite replaces the
        // ledger's inode. It is released when `_lock` is dropped.
        let _lock = lock_ledger(path).map_err(|_| SearchSkip::LedgerUnusable)?;
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return Err(SearchSkip::LedgerUnusable),
        };
        let today = day.format("%Y-%m-%d").to_string();
        let mut used = 0u32;
        let mut total = 0usize;
        let mut kept = String::new();
        let mut damaged = false;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            total += 1;
            let mut cols = line.split('\t');
            let d = cols.next().unwrap_or("");
            let who = cols.next().unwrap_or("");
            if NaiveDate::parse_from_str(d, "%Y-%m-%d").is_err() {
                damaged = true;
                used += 1;
                kept.push_str(&format!("{today}\t*\tdamaged line\n"));
            } else if d == today {
                kept.push_str(line);
                kept.push('\n');
                if who == provider.label() || who == "*" {
                    used += 1;
                }
            }
        }
        // The re-dating is written even when the cap then refuses the call, so a damaged line can
        // never hold every provider at its cap past today.
        if damaged {
            crate::write_atomic(path, kept.as_bytes()).map_err(|_| SearchSkip::LedgerUnusable)?;
        }
        if used >= self.cap {
            return Err(SearchSkip::Capped { cap: self.cap });
        }
        let line = format!(
            "{today}\t{}\t{}\n",
            provider.label(),
            chrono::Utc::now().to_rfc3339()
        );
        let written = if total > SEARCH_LEDGER_REWRITE_LINES {
            crate::write_atomic(path, format!("{kept}{line}").as_bytes())
        } else {
            append_line(path, &line)
        };
        written.map_err(|_| SearchSkip::LedgerUnusable)?;
        Ok(used + 1)
    }
}

fn lock_ledger(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(PathBuf::from(name))?;
    f.lock()?;
    Ok(f)
}

fn append_line(path: &std::path::Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(line.as_bytes())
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
    ProviderTimedOut,
    NoResults,
    Unreadable,
}

impl SearchSkip {
    /// Plain words, never a body and never a key.
    pub fn describe(&self) -> String {
        match self {
            SearchSkip::NoKey => "no key is configured".to_string(),
            SearchSkip::CoolingDown => {
                "skipped while cooling down after a rate limit or repeated failures".to_string()
            }
            SearchSkip::Capped { cap } => {
                format!(
                    "skipped because its daily cap of {cap} {} is reached",
                    if *cap == 1 { "call" } else { "calls" }
                )
            }
            SearchSkip::LedgerUnusable => {
                "skipped because the call ledger could not be read or written, so the call \
                 could not be counted"
                    .to_string()
            }
            SearchSkip::TimedOut { secs: 1 } => "timed out after 1 second".to_string(),
            SearchSkip::TimedOut { secs } => format!("timed out after {secs} seconds"),
            SearchSkip::Unreachable => "could not be reached".to_string(),
            SearchSkip::RateLimited => "rate limited the call (HTTP 429)".to_string(),
            SearchSkip::KeyRejected { status } => {
                format!("rejected the key (HTTP {status}), so the key is probably wrong or expired")
            }
            SearchSkip::ServerError { status } => format!("had a server error (HTTP {status})"),
            SearchSkip::ProviderTimedOut => "timed out on its side (HTTP 408)".to_string(),
            SearchSkip::NoResults => "returned no results".to_string(),
            SearchSkip::Unreadable => "returned a response that could not be read".to_string(),
        }
    }
}

/// What one provider looks like at the moment a call reaches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchCandidate {
    pub has_key: bool,
    pub cooling_down: bool,
    /// The call named this provider, so a cooldown does not hold it back. A missing key and
    /// the daily cap still do.
    pub named: bool,
}

/// May this provider be tried? `None` means yes. The cap is checked after this, when the call
/// is counted, so a provider that is skipped here is never counted. A named provider is tried
/// through its cooldown, because the caller asked for it.
pub fn decide_provider(c: SearchCandidate) -> Option<SearchSkip> {
    if !c.has_key {
        Some(SearchSkip::NoKey)
    } else if c.cooling_down && !c.named {
        Some(SearchSkip::CoolingDown)
    } else {
        None
    }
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
    let fail = |reason| SearchVerdict::FallThrough {
        reason,
        failure: true,
        cool_now: false,
    };
    match a {
        SearchAttempt::Results(r) if !r.is_empty() => SearchVerdict::Answer,
        // The provider worked and found nothing. Not a failure, so it does not count toward a
        // cooldown, but another provider may find something.
        SearchAttempt::Results(_) => SearchVerdict::FallThrough {
            reason: SearchSkip::NoResults,
            failure: false,
            cool_now: false,
        },
        SearchAttempt::TimedOut => fail(SearchSkip::TimedOut { secs: timeout_secs }),
        SearchAttempt::Unreachable => fail(SearchSkip::Unreachable),
        SearchAttempt::Unreadable => fail(SearchSkip::Unreadable),
        SearchAttempt::Status(429) => SearchVerdict::FallThrough {
            reason: SearchSkip::RateLimited,
            failure: true,
            cool_now: true,
        },
        SearchAttempt::Status(s @ (401 | 403)) => fail(SearchSkip::KeyRejected { status: *s }),
        // 408 is the provider giving up waiting: a timeout on its side, not a request this side
        // got wrong, so it falls through like one.
        SearchAttempt::Status(408) => fail(SearchSkip::ProviderTimedOut),
        SearchAttempt::Status(s) if *s >= 500 => fail(SearchSkip::ServerError { status: *s }),
        SearchAttempt::Status(s) if (400..500).contains(s) => SearchVerdict::Stop { status: *s },
        // A 1xx or 3xx. Redirects are never followed (the client is built with no redirect policy,
        // so a key header is never replayed to another host); one is as unreadable as a body that
        // does not parse.
        SearchAttempt::Status(_) => fail(SearchSkip::Unreadable),
    }
}

/// Failures in a row and the end of any cooldown, per provider, in memory only.
#[derive(Default)]
pub struct SearchHealth {
    per: HashMap<SearchProvider, (u32, Option<Instant>)>,
}

impl SearchHealth {
    /// Is `p` inside a cooldown at `now`? An expired cooldown is cleared here.
    pub fn cooling_down(&mut self, p: SearchProvider, now: Instant) -> bool {
        let entry = self.per.entry(p).or_default();
        match entry.1 {
            Some(until) if now < until => true,
            Some(_) => {
                entry.1 = None;
                false
            }
            None => false,
        }
    }

    /// Fold one verdict in. A 429 cools at once; a second failure in a row cools; anything the
    /// provider answered, results or none, clears the count. A `Stop` is this side's mistake
    /// and leaves the count alone.
    pub fn record(&mut self, p: SearchProvider, v: &SearchVerdict, now: Instant) {
        let entry = self.per.entry(p).or_default();
        match v {
            SearchVerdict::Answer
            | SearchVerdict::FallThrough {
                failure: false,
                cool_now: false,
                ..
            } => entry.0 = 0,
            SearchVerdict::FallThrough {
                failure, cool_now, ..
            } => {
                if *failure {
                    entry.0 += 1;
                }
                if *cool_now || entry.0 >= SEARCH_FAILURES_BEFORE_COOLDOWN {
                    entry.1 = Some(now + SEARCH_COOLDOWN);
                    entry.0 = 0;
                }
            }
            SearchVerdict::Stop { .. } => {}
        }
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
    /// The one provider to ask, or `None` for the fixed order with fall through.
    pub provider: Option<SearchProvider>,
}

impl SearchRequest {
    /// `query` is required and non blank; `count` is clamped to 1..=10; `country` must be two
    /// ASCII letters; `fresh_days` must be a positive whole number; `provider`, when set, must be
    /// one of [`SEARCH_PROVIDER_CHOICES`].
    pub fn from_args(args: &Value) -> Result<Self, String> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .ok_or_else(|| "`query` is required and must be a non empty string".to_string())?
            .to_string();
        if query.chars().count() > MAX_SEARCH_QUERY_CHARS {
            return Err(format!(
                "`query` is too long: at most {MAX_SEARCH_QUERY_CHARS} characters"
            ));
        }
        let count = match args.get("count") {
            None | Some(Value::Null) => DEFAULT_SEARCH_COUNT,
            Some(v) => {
                let n = v
                    .as_i64()
                    .or_else(|| v.as_f64().map(|f| f as i64))
                    .ok_or_else(|| "`count` must be a number from 1 to 10".to_string())?;
                n.clamp(1, MAX_SEARCH_COUNT as i64) as usize
            }
        };
        let country = match args.get("country") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let c = v.as_str().map(str::trim).unwrap_or("");
                if c.is_empty() {
                    None
                } else if c.len() == 2 && c.chars().all(|ch| ch.is_ascii_alphabetic()) {
                    Some(c.to_ascii_uppercase())
                } else {
                    return Err("`country` must be a two letter country code, like IT".to_string());
                }
            }
        };
        let fresh_days = match args.get("fresh_days") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64() {
                Some(n) if n >= 1 => Some(n.min(36_500) as u32),
                _ => {
                    return Err("`fresh_days` must be a whole number of days, 1 or more".to_string())
                }
            },
        };
        let provider = match args.get("provider") {
            None | Some(Value::Null) => None,
            // A number or any other non string is refused like an unknown name.
            Some(v) => SearchProvider::from_choice(v.as_str().unwrap_or(""))?,
        };
        Ok(Self {
            query,
            count,
            country,
            fresh_days,
            provider,
        })
    }

    /// The first day a `fresh_days` filter admits.
    fn since(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.fresh_days
            .map(|d| today - chrono::Duration::days(i64::from(d)))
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
/// [`SNIPPET_MAX_CHARS`] characters (the last of them an ellipsis when cut).
///
/// A `<` opens a tag only when a letter, `/`, `!` or `?` follows it, and only once a `>` closes
/// it: "price < 50" and "a <b" keep their text. Entities are decoded after the tags are gone, so
/// an encoded `&lt;` is text and stays.
pub fn clean_snippet(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('<') {
        text.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let opens = after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        match after.find('>').filter(|_| opens) {
            Some(close) => {
                text.push(' ');
                rest = &after[close + 1..];
            }
            None => {
                text.push('<');
                rest = after;
            }
        }
    }
    text.push_str(rest);
    let decoded = text
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let words: Vec<&str> = decoded.split_whitespace().collect();
    let joined = words.join(" ");
    // A tag that closed against punctuation leaves "bold ," behind; close the gap.
    let joined = [" ,", " .", " ;", " :", " !", " ?"]
        .iter()
        .fold(joined, |s, p| s.replace(p, &p[1..]));
    if joined.chars().count() <= SNIPPET_MAX_CHARS {
        return joined;
    }
    let mut cut: String = joined.chars().take(SNIPPET_MAX_CHARS - 1).collect();
    cut = cut.trim_end().to_string();
    cut.push('\u{2026}');
    cut
}

/// The `YYYY-MM-DD` at the front of a provider's date, or `None`.
pub fn published_day(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    let head = s.get(..10)?;
    NaiveDate::parse_from_str(head, "%Y-%m-%d").ok()?;
    Some(head.to_string())
}

/// Exa's request body: `type: "auto"`, highlights capped at [`HIGHLIGHT_MAX_CHARS`], no full
/// page text, `userLocation` for a country, `startPublishedDate` for `fresh_days`.
pub fn exa_body(req: &SearchRequest, today: NaiveDate) -> Value {
    let mut body = json!({
        "query": req.query,
        "type": "auto",
        "numResults": req.count,
        "contents": {
            "text": false,
            "highlights": {"maxCharacters": HIGHLIGHT_MAX_CHARS},
        },
    });
    if let Some(c) = &req.country {
        body["userLocation"] = json!(c);
    }
    if let Some(since) = req.since(today) {
        body["startPublishedDate"] = json!(format!("{}T00:00:00.000Z", since.format("%Y-%m-%d")));
    }
    body
}

/// Parallel's request body: mode `fast`, the query as both the objective and the one search
/// query, and the count, location and date under `advanced_settings`, where the API takes them.
pub fn parallel_body(req: &SearchRequest, today: NaiveDate) -> Value {
    let mut advanced = json!({"max_results": req.count});
    if let Some(c) = &req.country {
        advanced["location"] = json!(c.to_ascii_lowercase());
    }
    if let Some(since) = req.since(today) {
        advanced["source_policy"] = json!({"after_date": since.format("%Y-%m-%d").to_string()});
    }
    json!({
        "objective": req.query,
        "search_queries": [req.query],
        "mode": "fast",
        "max_chars_total": req.count * HIGHLIGHT_MAX_CHARS,
        "advanced_settings": advanced,
    })
}

/// Brave's query string: plan defaults, plus `country` when one is named and a `freshness`
/// date range for `fresh_days`.
pub fn brave_query(req: &SearchRequest, today: NaiveDate) -> Vec<(String, String)> {
    let mut q = vec![
        ("q".to_string(), req.query.clone()),
        ("count".to_string(), req.count.to_string()),
    ];
    if let Some(c) = &req.country {
        q.push(("country".to_string(), c.clone()));
    }
    if let Some(since) = req.since(today) {
        q.push((
            "freshness".to_string(),
            format!("{}to{}", since.format("%Y-%m-%d"), today.format("%Y-%m-%d")),
        ));
    }
    q
}

/// A provider's response body in the common shape, or `None` when it does not read as one.
/// A result with no URL is dropped; the list is cut to `count`.
pub fn parse_search_results(
    p: SearchProvider,
    body: &Value,
    count: usize,
) -> Option<Vec<SearchResult>> {
    let list = match p {
        SearchProvider::Exa | SearchProvider::Parallel => body.get("results")?.as_array()?,
        SearchProvider::Brave => match body.get("web") {
            // Brave omits `web` entirely when nothing matched, in a response still typed `search`.
            // Any other object (an error response sent with a 200, say) is unreadable.
            None => {
                return (body.get("type").and_then(Value::as_str) == Some("search")).then(Vec::new)
            }
            Some(web) => web.get("results")?.as_array()?,
        },
    };
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let joined = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" \u{2026} ")
            })
            .unwrap_or_default()
    };
    let out = list
        .iter()
        .filter_map(|r| {
            let url = text(r, "url");
            if url.is_empty() {
                return None;
            }
            let (snippet, published) = match p {
                SearchProvider::Exa => {
                    let h = joined(r, "highlights");
                    let s = if h.is_empty() { text(r, "summary") } else { h };
                    (
                        s,
                        published_day(r.get("publishedDate").and_then(Value::as_str)),
                    )
                }
                SearchProvider::Parallel => (
                    joined(r, "excerpts"),
                    published_day(r.get("publish_date").and_then(Value::as_str)),
                ),
                SearchProvider::Brave => (
                    text(r, "description"),
                    published_day(r.get("page_age").and_then(Value::as_str)),
                ),
            };
            Some(SearchResult {
                title: clean_snippet(&text(r, "title")),
                url,
                snippet: clean_snippet(&snippet),
                published,
            })
        })
        .collect::<Vec<_>>();
    // Results with no URL among them are not an empty answer: the body is not what this reads.
    if out.is_empty() && !list.is_empty() {
        return None;
    }
    Some(out.into_iter().take(count).collect())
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
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .user_agent(concat!("jesse-search-mcp/", env!("CARGO_PKG_VERSION")))
            // NEVER follow a redirect. reqwest strips only `Authorization` and cookies on a cross
            // host hop, so a 307 would replay `x-api-key` to wherever it pointed, and a 301 would
            // turn the POST into a GET whose 405 stopped the chain. A 3xx is judged unreadable.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            // The builder's error names no key: none has been set on anything yet.
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self { http })
    }

    async fn send_inner(
        &self,
        p: &SearchProviderConfig,
        req: &SearchRequest,
        today: NaiveDate,
    ) -> SearchAttempt {
        let Some(key) = p.key.as_ref() else {
            return SearchAttempt::Unreachable;
        };
        let url = format!("{}{}", p.base_url, p.provider.path());
        // The key is read back here and nowhere else, into one request header.
        let builder = match p.provider {
            SearchProvider::Exa => self
                .http
                .post(&url)
                .header("x-api-key", key.expose())
                .header("content-type", "application/json")
                .body(exa_body(req, today).to_string()),
            SearchProvider::Parallel => self
                .http
                .post(&url)
                .header("x-api-key", key.expose())
                .header("content-type", "application/json")
                .body(parallel_body(req, today).to_string()),
            SearchProvider::Brave => self
                .http
                .get(&url)
                .header("X-Subscription-Token", key.expose())
                .header("Accept", "application/json")
                .query(&brave_query(req, today)),
        };
        let resp = match builder.send().await {
            Ok(r) => r,
            // reqwest's error text can carry the URL, and Brave's URL carries the query, so only
            // the kind of failure travels on.
            Err(e) if e.is_timeout() => return SearchAttempt::TimedOut,
            Err(_) => return SearchAttempt::Unreachable,
        };
        if !resp.status().is_success() {
            // The body is never read: a provider's error text can echo what it was sent.
            return SearchAttempt::Status(resp.status().as_u16());
        }
        // Read in chunks and given up on past SEARCH_RESPONSE_MAX_BYTES, whether or not the
        // response declared a length: ten results with capped highlights are a few tens of KB.
        if resp
            .content_length()
            .is_some_and(|n| n > SEARCH_RESPONSE_MAX_BYTES as u64)
        {
            return SearchAttempt::Unreadable;
        }
        let mut resp = resp;
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > SEARCH_RESPONSE_MAX_BYTES {
                        return SearchAttempt::Unreadable;
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) if e.is_timeout() => return SearchAttempt::TimedOut,
                Err(_) => return SearchAttempt::Unreadable,
            }
        }
        match serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|body| parse_search_results(p.provider, &body, req.count))
        {
            Some(r) => SearchAttempt::Results(r),
            None => SearchAttempt::Unreadable,
        }
    }
}

impl SearchTransport for HttpSearchTransport {
    fn send<'a>(
        &'a self,
        provider: &'a SearchProviderConfig,
        req: &'a SearchRequest,
        today: NaiveDate,
    ) -> SearchFuture<'a, SearchAttempt> {
        Box::pin(self.send_inner(provider, req, today))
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

    /// A result with every configured key cut out of it. A provider that echoed the key it was sent
    /// into a title, URL or snippet would otherwise hand it to the turn.
    fn redact(&self, mut r: SearchResult) -> SearchResult {
        for key in self.cfg.providers.iter().filter_map(|p| p.key.as_ref()) {
            let k = key.expose();
            if k.is_empty() {
                continue;
            }
            for field in [&mut r.title, &mut r.url, &mut r.snippet] {
                if field.contains(k) {
                    *field = field.replace(k, "[redacted]");
                }
            }
        }
        r
    }

    /// One `web_search` call: the envelope, or one plain error.
    ///
    /// The providers are walked in [`SearchProvider::ORDER`]. Each is asked [`decide_provider`]
    /// first, then counted against the daily cap, then sent the request, and its outcome is
    /// [`judge_attempt`]ed. The first answer wins; every provider before it is in `fallbacks`
    /// with the reason it did not answer.
    ///
    /// A call that names a `provider` asks that one alone: it is tried through a cooldown, but
    /// still needs a key and a place under its daily cap, and whatever stops it is the error,
    /// with no fall through. Its outcome still updates the cooldown state for later calls.
    pub async fn search(&self, args: &Value) -> Result<Value, String> {
        let req = SearchRequest::from_args(args)?;
        let named = req.provider;
        if named.is_none() && !self.cfg.has_any_key() {
            return Err(NO_SEARCH_PROVIDER.to_string());
        }
        let timeout_secs = self.cfg.http_timeout.as_secs().max(1);
        let mut fallbacks: Vec<(SearchProvider, SearchSkip)> = Vec::new();
        for p in self
            .cfg
            .providers
            .iter()
            .filter(|p| named.is_none_or(|n| n == p.provider))
        {
            let label = p.provider.label();
            let cooling = self
                .health
                .lock()
                .await
                .cooling_down(p.provider, Instant::now());
            let candidate = SearchCandidate {
                has_key: p.key.is_some(),
                cooling_down: cooling,
                named: named.is_some(),
            };
            if let Some(skip) = decide_provider(candidate) {
                if named.is_some() {
                    return Err(named_failure(p.provider, &skip));
                }
                fallbacks.push((p.provider, skip));
                continue;
            }
            // Read per attempt, not once per call: a fallback made after UTC midnight is counted
            // on the day it is made.
            let today = (self.today)();
            if let Err(skip) = self.ledger.reserve(p.provider, today) {
                (self.log)(&format!("jesse-search-mcp: {label} {}", skip.describe()));
                if named.is_some() {
                    return Err(named_failure(p.provider, &skip));
                }
                fallbacks.push((p.provider, skip));
                continue;
            }
            let attempt = self.transport.send(p, &req, today).await;
            let verdict = judge_attempt(&attempt, timeout_secs);
            self.health
                .lock()
                .await
                .record(p.provider, &verdict, Instant::now());
            match verdict {
                SearchVerdict::Answer => {
                    let results: Vec<SearchResult> = match attempt {
                        SearchAttempt::Results(r) => {
                            r.into_iter().map(|r| self.redact(r)).collect()
                        }
                        _ => Vec::new(),
                    };
                    (self.log)(&format!(
                        "jesse-search-mcp: {label} answered with {} results after {} fallbacks",
                        results.len(),
                        fallbacks.len()
                    ));
                    return Ok(json!({
                        "provider": label,
                        "fallbacks": fallbacks
                            .iter()
                            .map(|(fp, why)| json!({"provider": fp.label(), "reason": why.describe()}))
                            .collect::<Vec<_>>(),
                        "results": results.iter().map(SearchResult::to_json).collect::<Vec<_>>(),
                    }));
                }
                SearchVerdict::FallThrough { reason, .. } => {
                    if matches!(reason, SearchSkip::KeyRejected { .. }) {
                        (self.log)(&format!(
                            "jesse-search-mcp: {label} is misconfigured: it {}",
                            reason.describe()
                        ));
                    } else {
                        (self.log)(&format!("jesse-search-mcp: {label} {}", reason.describe()));
                    }
                    if named.is_some() {
                        return Err(named_failure(p.provider, &reason));
                    }
                    fallbacks.push((p.provider, reason));
                }
                SearchVerdict::Stop { status } => {
                    (self.log)(&format!(
                        "jesse-search-mcp: {label} refused the request (HTTP {status})"
                    ));
                    let before = if fallbacks.is_empty() {
                        "No other provider was tried".to_string()
                    } else {
                        format!(
                            "Before it, {}. No provider after it was tried",
                            fallbacks
                                .iter()
                                .map(|(fp, why)| format!("{} {}", fp.label(), why.describe()))
                                .collect::<Vec<_>>()
                                .join("; ")
                        )
                    };
                    let tail = if named.is_some() {
                        format!("No other provider was tried, because the call named {label}.")
                    } else {
                        format!("{before}, because each would be sent the same request.")
                    };
                    return Err(format!(
                        "web search failed: {label} refused the request (HTTP {status}), so the \
                         query or its options were not accepted. {tail}"
                    ));
                }
            }
        }
        let each: Vec<String> = fallbacks
            .iter()
            .map(|(p, why)| format!("{} {}", p.label(), why.describe()))
            .collect();
        Err(format!(
            "web search failed: no provider answered. {}.",
            each.join("; ")
        ))
    }
}

/// The error for a call that named `p` when `p` did not answer, in the chain's own words.
fn named_failure(p: SearchProvider, why: &SearchSkip) -> String {
    let label = p.label();
    let what = match why {
        SearchSkip::NoKey => format!("no key is configured for {label}, so the call was not sent"),
        SearchSkip::Capped { cap } => format!(
            "{label} is capped for this UTC day: its daily cap of {cap} {} is reached, so the \
             call was not sent",
            if *cap == 1 { "call" } else { "calls" }
        ),
        other => format!("{label} {}", other.describe()),
    };
    format!(
        "web search failed: {what}. No other provider was tried, because the call named {label}."
    )
}

// ---------------------------------------------------------------------------------------
// Is it loaded on this turn
// ---------------------------------------------------------------------------------------

/// Does the harness serving a main turn load the `search` server? The turn is told about
/// `web_search` ([`crate::WEBSEARCH_CAPABILITY`]) exactly when this is true: a turn that cannot
/// reach the server must not be told to call it.
///
/// A spawned harness loads it when its main MCP config, read as JSON, has a `search` server:
/// `JESSE_MAIN_MCP_CONFIG` may spell the same entry with other spacing or key order. `direct`
/// reaches it through the gateway, which runs the main set.
pub fn main_turn_loads_search(cfg: &crate::Config, harness: &dyn crate::Harness) -> bool {
    match harness.runner() {
        crate::Runner::Spawned(h) => {
            mcp_config_has_server(crate::main_mcp_config(cfg, h), SEARCH_SERVER)
        }
        crate::Runner::InProcess(_) => {
            harness.id() == crate::DIRECT_ID && crate::mcpservers::MAIN_SET.contains(&SEARCH_SERVER)
        }
    }
}

/// Does this `--mcp-config` value (inline JSON) name `server`? A path or unparseable text says no.
fn mcp_config_has_server(config: &str, server: &str) -> bool {
    serde_json::from_str::<Value>(config)
        .ok()
        .and_then(|v| {
            v.get("mcpServers")
                .and_then(Value::as_object)
                .map(|m| m.contains_key(server))
        })
        .unwrap_or(false)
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
     local results, and `fresh_days` to prefer recent pages. You may set `provider` to ask one \
     search engine directly, for example to compare engines or to avoid one returning poor \
     results; the default, `auto`, asks the best one first and falls back to the others."
}

pub fn web_search_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "What to search for, in the language the results should be in."},
            "count": {"type": "integer", "minimum": 1, "maximum": MAX_SEARCH_COUNT, "default": DEFAULT_SEARCH_COUNT, "description": "How many results, 1 to 10."},
            "country": {"type": "string", "description": "Optional two letter country code, for example IT."},
            "fresh_days": {"type": "integer", "minimum": 1, "description": "Optional: only pages published in the last this many days, where the provider supports it."},
            "provider": {"type": "string", "enum": SEARCH_PROVIDER_CHOICES, "default": "auto", "description": "Optional: which search engine to ask. `auto` (the default) asks Exa, then Parallel, then Brave; a named one is asked alone, with no fallback."}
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
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        // Answered and survived, as `jesse-places-mcp` does: dropping the connection would take
        // the tool away for the rest of the turn.
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": format!("parse error: {e}")}
            }))
        }
    };
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    // A notification (no `id`) is never answered.
    let id = req.get("id").cloned()?;
    let ok = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
    let err = |code: i64, message: String| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    Some(match method {
        "initialize" => {
            let version = req
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or(FALLBACK_PROTOCOL_VERSION);
            ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "jesse-search-mcp", "version": env!("CARGO_PKG_VERSION")},
            }))
        }
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({"tools": search_tool_list()})),
        "tools/call" => {
            let params = req.get("params");
            let name = params
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if name != WEB_SEARCH_TOOL {
                return Some(err(-32602, format!("unknown tool: {name}")));
            }
            let args = params
                .and_then(|p| p.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            match client.search(&args).await {
                Ok(v) => ok(json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string()),
                    }],
                    "isError": false,
                })),
                // A failure is reported as one, never as an empty result list, which would read
                // as "the web has nothing on this".
                Err(e) => ok(json!({
                    "content": [{"type": "text", "text": e}],
                    "isError": true,
                })),
            }
        }
        other => err(-32601, format!("unknown method: {other}")),
    })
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
