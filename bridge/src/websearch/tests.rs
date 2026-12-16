//! `web_search` against three loopback fakes, one per provider, and the chain against a fake
//! transport on tokio's paused clock. Nothing here reaches a real service or a real Keychain:
//! every base URL is `127.0.0.1`, every key is a fixture string, and keys come from
//! [`FakeKeys`].

use std::net::SocketAddr;
use std::sync::Mutex;

use axum::{
    extract::{RawQuery, State},
    http::HeaderMap,
    response::IntoResponse,
    routing::{get, post},
    Router,
};

use super::*;

const EXA_KEY: &str = "FAKE-EXA-KEY-0001";
const PARALLEL_KEY: &str = "FAKE-PARALLEL-KEY-0002";
const BRAVE_KEY: &str = "FAKE-BRAVE-KEY-0003";
/// Every error body a fake returns carries this, and no output may.
const RAW_BODY_MARKER: &str = "RAW-PROVIDER-BODY-MARKER";

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

// ---- scratch ledger -------------------------------------------------------------------

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("jesse-websearch-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn ledger(&self) -> PathBuf {
        self.0.join(SEARCH_LEDGER_FILE)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- fake providers -------------------------------------------------------------------

#[derive(Clone)]
enum Behave {
    Ok(Value),
    Status(u16),
    Hang,
    /// A 307 to this URL.
    Redirect(String),
}

#[derive(Default)]
struct Seen {
    hits: usize,
    keys: Vec<String>,
    bodies: Vec<Value>,
    queries: Vec<String>,
}

#[derive(Clone)]
struct Fake {
    seen: Arc<Mutex<Seen>>,
    behave: Behave,
}

async fn fake_post(
    State(f): State<Fake>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    {
        let mut s = f.seen.lock().unwrap();
        s.hits += 1;
        s.keys.push(header(&headers, "x-api-key"));
        s.bodies
            .push(serde_json::from_str(&body).unwrap_or(Value::Null));
    }
    reply(&f.behave).await
}

async fn fake_get(
    State(f): State<Fake>,
    headers: HeaderMap,
    RawQuery(q): RawQuery,
) -> axum::response::Response {
    {
        let mut s = f.seen.lock().unwrap();
        s.hits += 1;
        s.keys.push(header(&headers, "x-subscription-token"));
        s.queries.push(q.unwrap_or_default());
    }
    reply(&f.behave).await
}

fn header(h: &HeaderMap, name: &str) -> String {
    h.get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

async fn reply(b: &Behave) -> axum::response::Response {
    match b {
        Behave::Ok(v) => axum::Json(v.clone()).into_response(),
        Behave::Status(code) => (
            axum::http::StatusCode::from_u16(*code).unwrap(),
            format!(r#"{{"error":"{RAW_BODY_MARKER} key={EXA_KEY}"}}"#),
        )
            .into_response(),
        Behave::Redirect(to) => (
            axum::http::StatusCode::TEMPORARY_REDIRECT,
            [(axum::http::header::LOCATION, to.clone())],
        )
            .into_response(),
        Behave::Hang => {
            std::future::pending::<()>().await;
            unreachable!()
        }
    }
}

async fn start(p: SearchProvider, behave: Behave) -> (String, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let state = Fake {
        seen: seen.clone(),
        behave,
    };
    let app = match p {
        SearchProvider::Brave => Router::new().route(p.path(), get(fake_get)),
        _ => Router::new().route(p.path(), post(fake_post)),
    }
    .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), seen)
}

fn exa_ok() -> Value {
    json!({"results": [
        {"title": "Exa one", "url": "https://exa.example/1", "publishedDate": "2026-12-15T08:00:00.000Z",
         "highlights": ["First <b>highlight</b>.", "Second highlight."]},
        {"title": "Exa two", "url": "https://exa.example/2", "publishedDate": null, "highlights": []}
    ]})
}

fn parallel_ok() -> Value {
    json!({"search_id": "s1", "results": [
        {"url": "https://parallel.example/1", "title": "Parallel one", "publish_date": "2026-12-14",
         "excerpts": ["An excerpt."]}
    ]})
}

fn brave_ok() -> Value {
    json!({"web": {"results": [
        {"title": "Brave one", "url": "https://brave.example/1",
         "description": "A <strong>bold</strong> claim &amp; more", "page_age": "2026-12-13T10:00:00"}
    ]}})
}

fn empty(p: SearchProvider) -> Value {
    match p {
        SearchProvider::Exa => json!({"results": []}),
        SearchProvider::Parallel => json!({"search_id": "s", "results": []}),
        SearchProvider::Brave => json!({"web": {"results": []}}),
    }
}

struct Rig {
    client: SearchClient,
    seen: HashMap<SearchProvider, Arc<Mutex<Seen>>>,
    log: Arc<Mutex<Vec<String>>>,
    _scratch: Scratch,
}

impl Rig {
    fn hits(&self, p: SearchProvider) -> usize {
        self.seen[&p].lock().unwrap().hits
    }
    fn log_text(&self) -> String {
        self.log.lock().unwrap().join("\n")
    }
}

fn provider(p: SearchProvider, key: Option<&str>, base: &str) -> SearchProviderConfig {
    SearchProviderConfig {
        provider: p,
        key: key.map(ApiKey::new),
        origin: if key.is_some() {
            SearchKeyOrigin::Environment
        } else {
            SearchKeyOrigin::Missing
        },
        base_url: base.to_string(),
    }
}

/// Three fakes, each with its own behaviour, and a client with all three keys unless `keys`
/// says otherwise.
async fn rig_with(
    tag: &str,
    exa: Behave,
    parallel: Behave,
    brave: Behave,
    keys: [bool; 3],
    cap: u32,
) -> Rig {
    let scratch = Scratch::new(tag);
    let mut seen = HashMap::new();
    let mut providers = Vec::new();
    for ((p, b), (k, has)) in SearchProvider::ORDER
        .into_iter()
        .zip([exa, parallel, brave])
        .zip([EXA_KEY, PARALLEL_KEY, BRAVE_KEY].into_iter().zip(keys))
    {
        let (base, s) = start(p, b).await;
        seen.insert(p, s);
        providers.push(provider(p, has.then_some(k), &base));
    }
    let cfg = SearchConfig {
        providers,
        http_timeout: Duration::from_millis(300),
        max_calls_per_day: cap,
        ledger: Some(scratch.ledger()),
    };
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = log.clone();
    let transport = Arc::new(HttpSearchTransport::new(cfg.http_timeout).unwrap());
    let client = SearchClient::with_parts(
        cfg,
        transport,
        Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_string())),
        Arc::new(|| day("2026-12-16")),
    );
    Rig {
        client,
        seen,
        log,
        _scratch: scratch,
    }
}

async fn rig(tag: &str, exa: Behave, parallel: Behave, brave: Behave) -> Rig {
    rig_with(tag, exa, parallel, brave, [true; 3], 500).await
}

fn q(query: &str) -> Value {
    json!({"query": query})
}

// ---- the order ------------------------------------------------------------------------

#[tokio::test]
async fn with_all_three_keys_a_query_goes_to_exa_only() {
    let r = rig(
        "exa-only",
        Behave::Ok(exa_ok()),
        Behave::Ok(parallel_ok()),
        Behave::Ok(brave_ok()),
    )
    .await;
    let out = r.client.search(&q("bakeries in Venice")).await.unwrap();
    assert_eq!(out["provider"], "exa");
    assert_eq!(out["fallbacks"], json!([]));
    assert_eq!(out["results"][0]["url"], "https://exa.example/1");
    assert_eq!(out["results"][0]["published"], "2026-12-15");
    assert_eq!(out["results"][1]["published"], Value::Null);
    assert_eq!(r.hits(SearchProvider::Exa), 1);
    assert_eq!(r.hits(SearchProvider::Parallel), 0);
    assert_eq!(r.hits(SearchProvider::Brave), 0);
    assert_eq!(
        r.seen[&SearchProvider::Exa].lock().unwrap().keys,
        vec![EXA_KEY]
    );
}

#[tokio::test]
async fn each_exa_failure_falls_through_to_parallel_and_names_exa_and_why() {
    let cases = [
        ("timeout", Behave::Hang, "timed out"),
        ("429", Behave::Status(429), "rate limited"),
        ("503", Behave::Status(503), "server error"),
        ("401", Behave::Status(401), "rejected the key"),
        ("403", Behave::Status(403), "rejected the key"),
        ("zero", Behave::Ok(empty(SearchProvider::Exa)), "no results"),
    ];
    for (tag, exa, why) in cases {
        let r = rig(
            &format!("fall-{tag}"),
            exa,
            Behave::Ok(parallel_ok()),
            Behave::Ok(brave_ok()),
        )
        .await;
        let out = r.client.search(&q("orari farmacia Mestre")).await.unwrap();
        assert_eq!(out["provider"], "parallel", "{tag}: {out}");
        let fb = out["fallbacks"].as_array().unwrap();
        assert_eq!(fb.len(), 1, "{tag}: {out}");
        assert_eq!(fb[0]["provider"], "exa", "{tag}");
        let reason = fb[0]["reason"].as_str().unwrap();
        assert!(reason.contains(why), "{tag}: {reason}");
        assert_eq!(
            r.hits(SearchProvider::Brave),
            0,
            "{tag}: Brave must not be called"
        );
        if tag == "401" || tag == "403" {
            assert!(
                r.log_text().contains("misconfigured"),
                "{tag}: {}",
                r.log_text()
            );
        }
    }
}

#[tokio::test]
async fn exa_and_parallel_both_failing_reaches_brave() {
    let r = rig(
        "brave-last",
        Behave::Status(500),
        Behave::Status(429),
        Behave::Ok(brave_ok()),
    )
    .await;
    let out = r.client.search(&q("news")).await.unwrap();
    assert_eq!(out["provider"], "brave");
    assert_eq!(r.hits(SearchProvider::Exa), 1);
    assert_eq!(r.hits(SearchProvider::Parallel), 1);
    assert_eq!(r.hits(SearchProvider::Brave), 1);
    let fb = out["fallbacks"].as_array().unwrap();
    assert_eq!(fb[0]["provider"], "exa");
    assert_eq!(fb[1]["provider"], "parallel");
    assert_eq!(out["results"][0]["snippet"], "A bold claim & more");
    assert_eq!(out["results"][0]["published"], "2026-12-13");
}

#[tokio::test]
async fn all_three_failing_is_one_plain_error_naming_each() {
    let r = rig(
        "all-fail",
        Behave::Status(502),
        Behave::Hang,
        Behave::Status(429),
    )
    .await;
    let e = r.client.search(&q("news")).await.unwrap_err();
    assert!(e.contains("exa") && e.contains("server error"), "{e}");
    assert!(e.contains("parallel") && e.contains("timed out"), "{e}");
    assert!(e.contains("brave") && e.contains("rate limited"), "{e}");
}

#[tokio::test]
async fn a_400_from_exa_comes_back_and_nothing_else_is_called() {
    let r = rig(
        "exa-400",
        Behave::Status(400),
        Behave::Ok(parallel_ok()),
        Behave::Ok(brave_ok()),
    )
    .await;
    let e = r.client.search(&q("news")).await.unwrap_err();
    assert!(e.contains("exa") && e.contains("400"), "{e}");
    assert_eq!(r.hits(SearchProvider::Parallel), 0);
    assert_eq!(r.hits(SearchProvider::Brave), 0);
}

// ---- cooldown, on the paused clock ----------------------------------------------------

/// Answers from a script per provider, with no HTTP, so the clock can be paused.
struct ScriptedTransport {
    script: Mutex<HashMap<SearchProvider, Vec<SearchAttempt>>>,
    calls: Mutex<Vec<SearchProvider>>,
}

impl SearchTransport for ScriptedTransport {
    fn send<'a>(
        &'a self,
        provider: &'a SearchProviderConfig,
        _req: &'a SearchRequest,
        _today: NaiveDate,
    ) -> SearchFuture<'a, SearchAttempt> {
        let p = provider.provider;
        self.calls.lock().unwrap().push(p);
        let next = {
            let mut s = self.script.lock().unwrap();
            let v = s.entry(p).or_default();
            if v.is_empty() {
                SearchAttempt::Results(vec![result(p.label())])
            } else {
                v.remove(0)
            }
        };
        Box::pin(async move { next })
    }
}

fn result(t: &str) -> SearchResult {
    SearchResult {
        title: t.to_string(),
        url: format!("https://{t}.example/"),
        snippet: String::new(),
        published: None,
    }
}

fn scripted(
    tag: &str,
    script: Vec<(SearchProvider, Vec<SearchAttempt>)>,
) -> (SearchClient, Arc<ScriptedTransport>, Scratch) {
    let scratch = Scratch::new(tag);
    let t = Arc::new(ScriptedTransport {
        script: Mutex::new(script.into_iter().collect()),
        calls: Mutex::new(Vec::new()),
    });
    let cfg = SearchConfig {
        providers: SearchProvider::ORDER
            .into_iter()
            .map(|p| provider(p, Some("FAKE-KEY"), "http://127.0.0.1:1"))
            .collect(),
        http_timeout: Duration::from_secs(10),
        max_calls_per_day: 500,
        ledger: Some(scratch.ledger()),
    };
    let client = SearchClient::with_parts(
        cfg,
        t.clone(),
        Arc::new(|_: &str| {}),
        Arc::new(|| day("2026-12-16")),
    );
    (client, t, scratch)
}

#[tokio::test(start_paused = true)]
async fn a_429_cools_the_provider_for_sixty_seconds_then_it_is_tried_again() {
    let (client, t, _s) = scripted(
        "cool-429",
        vec![(SearchProvider::Exa, vec![SearchAttempt::Status(429)])],
    );
    let first = client.search(&q("a")).await.unwrap();
    assert_eq!(first["provider"], "parallel");

    tokio::time::advance(Duration::from_secs(59)).await;
    let second = client.search(&q("b")).await.unwrap();
    assert_eq!(second["provider"], "parallel");
    assert!(second["fallbacks"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("cooling down"));

    tokio::time::advance(Duration::from_secs(2)).await;
    let third = client.search(&q("c")).await.unwrap();
    assert_eq!(third["provider"], "exa");
    assert_eq!(
        *t.calls.lock().unwrap(),
        vec![
            SearchProvider::Exa,
            SearchProvider::Parallel,
            SearchProvider::Parallel,
            SearchProvider::Exa,
        ],
        "Exa is not called during the cooldown and is called after it"
    );
}

#[tokio::test(start_paused = true)]
async fn two_failures_in_a_row_start_a_cooldown_and_one_does_not() {
    let (client, t, _s) = scripted(
        "cool-two",
        vec![(
            SearchProvider::Exa,
            vec![SearchAttempt::Status(503), SearchAttempt::TimedOut],
        )],
    );
    assert_eq!(
        client.search(&q("a")).await.unwrap()["provider"],
        "parallel"
    );
    assert_eq!(
        client.search(&q("b")).await.unwrap()["provider"],
        "parallel"
    );
    // Two failures: the third call skips Exa without calling it.
    assert_eq!(
        client.search(&q("c")).await.unwrap()["provider"],
        "parallel"
    );
    assert_eq!(
        t.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|p| **p == SearchProvider::Exa)
            .count(),
        2
    );
    tokio::time::advance(SEARCH_COOLDOWN + Duration::from_secs(1)).await;
    assert_eq!(client.search(&q("d")).await.unwrap()["provider"], "exa");
}

// ---- the pure decision ----------------------------------------------------------------

#[test]
fn decide_skips_a_provider_with_no_key_or_in_cooldown() {
    let ok = SearchCandidate {
        has_key: true,
        cooling_down: false,
    };
    assert_eq!(decide_provider(ok), None);
    assert_eq!(
        decide_provider(SearchCandidate {
            has_key: false,
            ..ok
        }),
        Some(SearchSkip::NoKey)
    );
    assert_eq!(
        decide_provider(SearchCandidate {
            cooling_down: true,
            ..ok
        }),
        Some(SearchSkip::CoolingDown)
    );
}

#[test]
fn judge_falls_through_on_every_provider_failure_and_stops_on_our_own_4xx() {
    let fall =
        |a: SearchAttempt| matches!(judge_attempt(&a, 10), SearchVerdict::FallThrough { .. });
    assert!(fall(SearchAttempt::TimedOut));
    assert!(fall(SearchAttempt::Unreachable));
    assert!(fall(SearchAttempt::Unreadable));
    assert!(fall(SearchAttempt::Results(vec![])));
    for s in [401, 403, 429, 408, 500, 502, 503, 504] {
        assert!(fall(SearchAttempt::Status(s)), "{s}");
    }
    for s in [400, 404, 405, 413, 422] {
        assert_eq!(
            judge_attempt(&SearchAttempt::Status(s), 10),
            SearchVerdict::Stop { status: s },
            "{s}"
        );
    }
    assert_eq!(
        judge_attempt(&SearchAttempt::Results(vec![result("x")]), 10),
        SearchVerdict::Answer
    );
    assert!(matches!(
        judge_attempt(&SearchAttempt::Status(429), 10),
        SearchVerdict::FallThrough { cool_now: true, .. }
    ));
}

// ---- keys -----------------------------------------------------------------------------

struct FakeKeys(HashMap<String, String>);

impl SearchKeySource for FakeKeys {
    fn find(&self, service: &str, account: &str) -> Option<String> {
        self.0.get(&format!("{service}/{account}")).cloned()
    }
}

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let m: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |k: &str| m.get(k).cloned()
}

#[tokio::test]
async fn a_keychain_key_is_used_an_env_key_wins_and_a_missing_key_skips_the_provider() {
    let (exa_base, exa_seen) =
        start(SearchProvider::Exa, Behave::Ok(empty(SearchProvider::Exa))).await;
    let (par_base, par_seen) = start(SearchProvider::Parallel, Behave::Status(503)).await;
    let (brave_base, brave_seen) = start(SearchProvider::Brave, Behave::Ok(brave_ok())).await;
    let scratch = Scratch::new("keys");
    let state = scratch.0.to_string_lossy().to_string();
    let keys = FakeKeys(
        [
            (
                "jesse-search-test/exa".to_string(),
                "KEYCHAIN-EXA".to_string(),
            ),
            (
                "jesse-search-test/parallel".to_string(),
                "KEYCHAIN-PARALLEL".to_string(),
            ),
        ]
        .into_iter()
        .collect(),
    );
    let env = env_of(&[
        ("JESSE_SEARCH_KEYCHAIN_SERVICE", "jesse-search-test"),
        ("JESSE_SEARCH_PARALLEL_API_KEY", "ENV-PARALLEL"),
        ("JESSE_SEARCH_EXA_BASE_URL", &exa_base),
        ("JESSE_SEARCH_PARALLEL_BASE_URL", &par_base),
        ("JESSE_SEARCH_BRAVE_BASE_URL", &brave_base),
        ("JESSE_STATE_DIR", &state),
    ]);
    let cfg = SearchConfig::from_sources(&env, &keys);
    let origins: Vec<SearchKeyOrigin> = cfg.providers.iter().map(|p| p.origin).collect();
    assert_eq!(
        origins,
        vec![
            SearchKeyOrigin::Keychain,
            SearchKeyOrigin::Environment,
            SearchKeyOrigin::Missing
        ]
    );
    let report = cfg.key_report();
    for word in [
        "exa",
        "keychain",
        "parallel",
        "environment",
        "brave",
        "missing",
    ] {
        assert!(report.contains(word), "{report}");
    }
    for secret in ["KEYCHAIN-EXA", "KEYCHAIN-PARALLEL", "ENV-PARALLEL"] {
        assert!(!report.contains(secret), "{report}");
        assert!(!format!("{cfg:?}").contains(secret));
    }
    assert_eq!(
        cfg.http_timeout,
        Duration::from_secs(DEFAULT_SEARCH_HTTP_TIMEOUT_SECS)
    );
    assert_eq!(cfg.max_calls_per_day, DEFAULT_SEARCH_MAX_CALLS_PER_DAY);
    assert_eq!(cfg.ledger, Some(scratch.ledger()));

    let client = SearchClient::with_parts(
        cfg.clone(),
        Arc::new(HttpSearchTransport::new(Duration::from_secs(5)).unwrap()),
        Arc::new(|_: &str| {}),
        Arc::new(|| day("2026-12-16")),
    );
    let e = client.search(&q("x")).await.unwrap_err();
    assert_eq!(exa_seen.lock().unwrap().keys, vec!["KEYCHAIN-EXA"]);
    assert_eq!(par_seen.lock().unwrap().keys, vec!["ENV-PARALLEL"]);
    assert_eq!(brave_seen.lock().unwrap().hits, 0, "no key, no call");
    assert!(e.contains("brave") && e.contains("no key"), "{e}");

    // The service name defaults when the variable is unset.
    let seen = FakeKeys(
        [(
            format!("{DEFAULT_SEARCH_KEYCHAIN_SERVICE}/brave"),
            "KC-BRAVE".to_string(),
        )]
        .into_iter()
        .collect(),
    );
    let cfg = SearchConfig::from_sources(
        &env_of(&[
            ("JESSE_SEARCH_HTTP_TIMEOUT_SECS", "3"),
            ("JESSE_SEARCH_MAX_CALLS_PER_DAY", "7"),
        ]),
        &seen,
    );
    assert_eq!(cfg.providers[2].origin, SearchKeyOrigin::Keychain);
    assert_eq!(cfg.http_timeout, Duration::from_secs(3));
    assert_eq!(cfg.max_calls_per_day, 7);
    assert_eq!(cfg.providers[0].base_url, "https://api.exa.ai");
}

#[tokio::test]
async fn with_no_key_at_all_the_tool_still_registers_and_says_no_provider_is_configured() {
    let cfg = SearchConfig::from_sources(&env_of(&[]), &FakeKeys(HashMap::new()));
    assert!(!cfg.has_any_key());
    let client = SearchClient::new(cfg).unwrap();
    let list = handle_search_mcp_line(&client, r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
        .await
        .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], WEB_SEARCH_TOOL);
    let call = handle_search_mcp_line(
        &client,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"web_search","arguments":{"query":"x"}}}"#,
    )
    .await
    .unwrap();
    assert_eq!(call["result"]["isError"], true);
    assert_eq!(call["result"]["content"][0]["text"], NO_SEARCH_PROVIDER);
    // A notification is never answered.
    assert!(handle_search_mcp_line(
        &client,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
    )
    .await
    .is_none());
}

// ---- the daily cap --------------------------------------------------------------------

#[tokio::test]
async fn the_daily_cap_skips_a_provider_once_reached_and_resets_the_next_day() {
    let scratch = Scratch::new("cap");
    let t = Arc::new(ScriptedTransport {
        script: Mutex::new(HashMap::new()),
        calls: Mutex::new(Vec::new()),
    });
    let today = Arc::new(Mutex::new(day("2026-12-16")));
    let clock = today.clone();
    let client = SearchClient::with_parts(
        SearchConfig {
            providers: SearchProvider::ORDER
                .into_iter()
                .map(|p| provider(p, Some("FAKE-KEY"), "http://127.0.0.1:1"))
                .collect(),
            http_timeout: Duration::from_secs(10),
            max_calls_per_day: 2,
            ledger: Some(scratch.ledger()),
        },
        t.clone(),
        Arc::new(|_: &str| {}),
        Arc::new(move || *clock.lock().unwrap()),
    );
    assert_eq!(client.search(&q("a")).await.unwrap()["provider"], "exa");
    assert_eq!(client.search(&q("b")).await.unwrap()["provider"], "exa");
    let third = client.search(&q("c")).await.unwrap();
    assert_eq!(third["provider"], "parallel");
    assert!(third["fallbacks"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("daily cap"));
    *today.lock().unwrap() = day("2026-12-17");
    assert_eq!(client.search(&q("d")).await.unwrap()["provider"], "exa");
    assert_eq!(
        *t.calls.lock().unwrap(),
        vec![
            SearchProvider::Exa,
            SearchProvider::Exa,
            SearchProvider::Parallel,
            SearchProvider::Exa,
        ]
    );
}

#[test]
fn a_ledger_that_cannot_be_used_skips_the_provider() {
    let none = SearchLedger::new(None, 5);
    assert_eq!(
        none.reserve(SearchProvider::Exa, day("2026-12-16")),
        Err(SearchSkip::LedgerUnusable)
    );
    let scratch = Scratch::new("ledger-dir");
    // A directory where the file should be: unreadable and unwritable.
    std::fs::create_dir_all(scratch.ledger()).unwrap();
    let dir = SearchLedger::new(Some(scratch.ledger()), 5);
    assert_eq!(
        dir.reserve(SearchProvider::Exa, day("2026-12-16")),
        Err(SearchSkip::LedgerUnusable)
    );
}

// ---- what is sent and what comes back -------------------------------------------------

#[tokio::test]
async fn country_it_sets_each_providers_italian_location_and_count_is_honoured() {
    let r = rig(
        "italy",
        Behave::Status(500),
        Behave::Status(500),
        Behave::Ok(brave_ok()),
    )
    .await;
    let _ = r
        .client
        .search(&json!({"query": "farmacie di turno Venezia", "count": 3, "country": "it", "fresh_days": 7}))
        .await
        .unwrap();
    let exa = r.seen[&SearchProvider::Exa].lock().unwrap().bodies[0].clone();
    assert_eq!(exa["userLocation"], "IT");
    assert_eq!(exa["numResults"], 3);
    assert_eq!(exa["type"], "auto");
    assert_eq!(exa["contents"]["highlights"]["maxCharacters"], 1000);
    assert!(exa["contents"].get("text").is_none_or(|t| t == false));
    assert_eq!(exa["startPublishedDate"], "2026-12-09T00:00:00.000Z");
    let par = r.seen[&SearchProvider::Parallel].lock().unwrap().bodies[0].clone();
    assert_eq!(par["mode"], "fast");
    assert_eq!(par["objective"], "farmacie di turno Venezia");
    assert_eq!(par["search_queries"], json!(["farmacie di turno Venezia"]));
    assert_eq!(par["advanced_settings"]["location"], "it");
    assert_eq!(par["advanced_settings"]["max_results"], 3);
    assert_eq!(
        par["advanced_settings"]["source_policy"]["after_date"],
        "2026-12-09"
    );
    let brave = r.seen[&SearchProvider::Brave].lock().unwrap().queries[0].clone();
    assert!(brave.contains("country=IT"), "{brave}");
    assert!(brave.contains("count=3"), "{brave}");
    assert!(
        brave.contains("freshness=2026-12-09to2026-12-16"),
        "{brave}"
    );

    // Without a country, no location field is sent at all.
    let plain = exa_body(
        &SearchRequest::from_args(&q("x")).unwrap(),
        day("2026-12-16"),
    );
    assert!(plain.get("userLocation").is_none());
    assert_eq!(plain["numResults"], DEFAULT_SEARCH_COUNT);
    let par_plain = parallel_body(
        &SearchRequest::from_args(&q("x")).unwrap(),
        day("2026-12-16"),
    );
    assert!(par_plain["advanced_settings"].get("location").is_none());
}

#[test]
fn count_is_clamped_and_bad_arguments_are_refused() {
    let c = |v: Value| SearchRequest::from_args(&v).map(|r| r.count);
    assert_eq!(c(json!({"query": "x"})), Ok(5));
    assert_eq!(c(json!({"query": "x", "count": 0})), Ok(1));
    assert_eq!(c(json!({"query": "x", "count": 50})), Ok(10));
    assert!(SearchRequest::from_args(&json!({})).is_err());
    assert!(SearchRequest::from_args(&json!({"query": "   "})).is_err());
    assert!(SearchRequest::from_args(&json!({"query": "x", "country": "ITA"})).is_err());
    assert_eq!(
        SearchRequest::from_args(&json!({"query": "x", "country": "it"}))
            .unwrap()
            .country
            .as_deref(),
        Some("IT")
    );
}

#[tokio::test]
async fn results_are_cut_to_count_and_snippets_to_500_characters_without_html() {
    let long = format!("<p>{}</p>", "word ".repeat(400));
    let many: Vec<Value> = (0..8)
        .map(|i| json!({"title": format!("t{i}"), "url": format!("https://e.example/{i}"), "highlights": [long.clone()]}))
        .collect();
    let r = rig(
        "trim",
        Behave::Ok(json!({"results": many})),
        Behave::Ok(parallel_ok()),
        Behave::Ok(brave_ok()),
    )
    .await;
    let out = r
        .client
        .search(&json!({"query": "x", "count": 4}))
        .await
        .unwrap();
    let results = out["results"].as_array().unwrap();
    assert_eq!(results.len(), 4);
    for res in results {
        let s = res["snippet"].as_str().unwrap();
        assert!(
            s.chars().count() <= SNIPPET_MAX_CHARS,
            "{}",
            s.chars().count()
        );
        assert!(!s.contains('<') && !s.contains('>'), "{s}");
    }
    assert_eq!(
        clean_snippet("A <strong>bold</strong>\n claim &amp; &quot;more&quot;"),
        "A bold claim & \"more\""
    );
    assert_eq!(
        published_day(Some("2026-12-13T10:00:00")),
        Some("2026-12-13".to_string())
    );
    assert_eq!(published_day(Some("2 days ago")), None);
    assert_eq!(published_day(None), None);
}

// ---- no key and no raw body, anywhere -------------------------------------------------

#[tokio::test]
async fn no_key_and_no_raw_body_reaches_any_output_error_or_log_line() {
    let r = rig(
        "leak",
        Behave::Status(401),
        Behave::Status(503),
        Behave::Status(400),
    )
    .await;
    r.client.log_key_sources();
    let e = r.client.search(&q("x")).await.unwrap_err();
    let r2 = rig(
        "leak-ok",
        Behave::Status(403),
        Behave::Status(429),
        Behave::Ok(brave_ok()),
    )
    .await;
    r2.client.log_key_sources();
    let ok = r2.client.search(&q("x")).await.unwrap().to_string();
    let call = handle_search_mcp_line(
        &r.client,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"web_search","arguments":{"query":"x"}}}"#,
    )
    .await
    .unwrap()
    .to_string();
    let everything = [e, ok, call, r.log_text(), r2.log_text()].join("\n");
    assert!(!r.log_text().is_empty() && !r2.log_text().is_empty());
    for secret in [EXA_KEY, PARALLEL_KEY, BRAVE_KEY, RAW_BODY_MARKER] {
        assert!(
            !everything.contains(secret),
            "{secret} leaked:\n{everything}"
        );
    }
}

// ---- is it loaded on this turn --------------------------------------------------------

/// The turn is told about `web_search` exactly when its harness's main config carries the
/// `search` entry, and never on `direct`, whose shipped posture grants it nothing.
#[test]
fn a_turn_loads_search_exactly_when_its_main_config_carries_the_entry() {
    use crate::{ClaudeCode, Codex, Direct};
    let shipped = crate::testutil::test_config();
    let entry = crate::mcpservers::render_entry(crate::mcpservers::row(SEARCH_SERVER).unwrap());
    let carries = crate::MAIN_CHILD_MCP_CONFIG.contains(&entry);
    assert_eq!(main_turn_loads_search(&shipped, &ClaudeCode), carries);
    assert_eq!(main_turn_loads_search(&shipped, &Codex), carries);

    let mut with = crate::testutil::test_config();
    with.main_mcp_config = Some(format!(r#"{{"mcpServers":{{{entry}}}}}"#));
    assert!(main_turn_loads_search(&with, &ClaudeCode));
    assert!(!main_turn_loads_search(&with, &Direct));

    let mut without = crate::testutil::test_config();
    without.main_mcp_config = Some(r#"{"mcpServers":{}}"#.to_string());
    assert!(!main_turn_loads_search(&without, &ClaudeCode));
}

/// A key no header can carry (a control character inside it) is skipped at startup, named as
/// malformed without its value, and never sent or counted.
#[test]
fn a_key_that_cannot_be_a_header_is_skipped_and_reported_without_its_value() {
    let cfg = SearchConfig::from_sources(
        &env_of(&[("JESSE_SEARCH_EXA_API_KEY", "BAD\u{7}KEY-SECRET")]),
        &FakeKeys(HashMap::new()),
    );
    assert_eq!(cfg.providers[0].origin, SearchKeyOrigin::Malformed);
    assert!(cfg.providers[0].key.is_none());
    let report = cfg.key_report();
    assert!(report.contains("exa key malformed"), "{report}");
    assert!(!report.contains("KEY-SECRET"), "{report}");
}

// ---- review round: redirects, 408, unreachable, damaged ledger, Brave error bodies --------

/// A redirect is never followed: a 307 would replay the key header to another host. Exa's
/// 307 is judged unreadable and Parallel answers; the redirect target hears nothing.
#[tokio::test]
async fn a_redirect_is_not_followed_so_no_key_reaches_its_target_and_parallel_answers() {
    let (sink, sink_seen) = start(SearchProvider::Exa, Behave::Ok(exa_ok())).await;
    let r = rig(
        "redirect",
        Behave::Redirect(format!("{sink}/search")),
        Behave::Ok(parallel_ok()),
        Behave::Ok(brave_ok()),
    )
    .await;
    let out = r.client.search(&q("x")).await.unwrap();
    assert_eq!(out["provider"], "parallel", "{out}");
    assert!(out["fallbacks"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("could not be read"));
    assert_eq!(
        sink_seen.lock().unwrap().hits,
        0,
        "the redirect was followed"
    );
    assert_eq!(r.hits(SearchProvider::Brave), 0);
}

/// A 408 is the provider timing out on its side, so it falls through rather than stopping.
#[tokio::test]
async fn a_408_from_exa_falls_through_to_parallel() {
    let r = rig(
        "408",
        Behave::Status(408),
        Behave::Ok(parallel_ok()),
        Behave::Ok(brave_ok()),
    )
    .await;
    let out = r.client.search(&q("x")).await.unwrap();
    assert_eq!(out["provider"], "parallel");
    assert!(out["fallbacks"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("408"));
}

/// Nothing listening at Exa's address: a connection error, and Parallel answers.
#[tokio::test]
async fn an_unreachable_exa_falls_through_to_parallel() {
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let mut r = rig(
        "unreachable",
        Behave::Ok(exa_ok()),
        Behave::Ok(parallel_ok()),
        Behave::Ok(brave_ok()),
    )
    .await;
    r.client.cfg.providers[0].base_url = format!("http://{closed}");
    let out = r.client.search(&q("x")).await.unwrap();
    assert_eq!(out["provider"], "parallel");
    assert!(out["fallbacks"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("could not be reached"));
    assert_eq!(r.hits(SearchProvider::Brave), 0);
}

/// A damaged line counts against every provider today (fail closed) and is re-dated, so it
/// stops counting tomorrow rather than holding every provider at its cap forever.
#[test]
fn a_damaged_ledger_line_counts_today_and_ages_out_tomorrow() {
    let scratch = Scratch::new("damaged");
    std::fs::write(scratch.ledger(), "2026-1\ngarbage\u{fffd}\n").unwrap();
    let ledger = SearchLedger::new(Some(scratch.ledger()), 2);
    let d = day("2026-12-16");
    assert_eq!(
        ledger.reserve(SearchProvider::Exa, d),
        Err(SearchSkip::Capped { cap: 2 }),
        "two damaged lines count against the cap of 2"
    );
    assert_eq!(
        ledger.reserve(SearchProvider::Brave, d),
        Err(SearchSkip::Capped { cap: 2 }),
        "and against every provider"
    );
    assert_eq!(
        ledger.reserve(SearchProvider::Exa, day("2026-12-17")),
        Ok(1)
    );
    assert_eq!(
        ledger.reserve(SearchProvider::Exa, day("2026-12-17")),
        Ok(2)
    );
}

/// An unusable ledger skips every provider, and the tool says so by name.
#[tokio::test]
async fn an_unusable_ledger_is_reported_for_each_provider_and_nothing_is_called() {
    let mut r = rig(
        "no-ledger",
        Behave::Ok(exa_ok()),
        Behave::Ok(parallel_ok()),
        Behave::Ok(brave_ok()),
    )
    .await;
    r.client.ledger = SearchLedger::new(None, 500);
    let e = r.client.search(&q("x")).await.unwrap_err();
    for p in ["exa", "parallel", "brave"] {
        assert!(
            e.contains(&format!("{p} skipped because the call ledger")),
            "{e}"
        );
    }
    for p in SearchProvider::ORDER {
        assert_eq!(r.hits(p), 0);
    }
}

/// A 200 from Brave that is not a search response is unreadable, not "no results", and a list
/// whose every result lacks a URL is unreadable too.
#[test]
fn a_non_search_body_and_a_url_less_list_are_unreadable() {
    let brave = SearchProvider::Brave;
    assert_eq!(
        parse_search_results(brave, &json!({"type": "ErrorResponse"}), 5),
        None
    );
    assert_eq!(
        parse_search_results(brave, &json!({"type": "search"}), 5),
        Some(vec![])
    );
    assert_eq!(
        parse_search_results(
            SearchProvider::Exa,
            &json!({"results": [{"title": "t"}]}),
            5
        ),
        None
    );
    assert_eq!(
        parse_search_results(SearchProvider::Exa, &json!({"results": []}), 5),
        Some(vec![])
    );
}
