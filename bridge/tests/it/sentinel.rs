//! The sentinel, end to end over loopback.
//!
//! Two stand-ins do all the work here, and both are deliberate:
//!
//!   * A FAKE BRIDGE — a real axum server on 127.0.0.1 that answers `/health` and
//!     `/jesse/schedule` and gates them with the bridge's OWN [`check_auth`]. That is what
//!     makes the token-disjointness test worth something: the sentinel's token is refused by
//!     the same function every real bridge route calls, not by a mock that agrees with the
//!     test.
//!
//!   * A FAKE `launchctl` — a shell script that appends its argv to a file and exits. The
//!     verbs and the watchdog are only reachable through `launchctl`, and the one thing worth
//!     asserting about them is exactly which service targets they addressed and how many
//!     times. A recording shim answers that; a mocked-out Rust seam would only assert that
//!     the code called the seam.
//!
//! Nothing here touches a real launchd domain, a real tailnet, or the real vault.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use jesse_bridge::check_auth;
use jesse_bridge::sentinel::{
    now_ms, probe_tailscale, sentinel_app, tick, Bins, LoadTiming, ProbeState, Sentinel,
    SentinelConfig, ServiceSlot, DEFAULT_SENTINEL_PORT, MAX_KICKSTARTS_PER_HOUR, SERVICE_SLOTS,
    TAILSCALE_DOWN_MS,
};
use serde_json::{json, Value};

// The one way a test writes a script it will spawn (the ETXTBSY race is described in
// `src/testutil/executable.rs`, which `tests/common` loads once for the whole binary).
use crate::common::executable::write_executable;

const BRIDGE_TOKEN: &str = "bridge-token-aaaaaaaaaaaaaaaa";
const SENTINEL_TOKEN: &str = "sentinel-token-bbbbbbbbbbbbbb";

// ---- Scratch ------------------------------------------------------------------------

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "jesse-sentinel-it-{name}-{}",
            jesse_bridge::random_hex()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Write an executable `/bin/sh` script that records its argv (one line per invocation) into
/// `record`, then exits with `code`. `sleep_secs` makes it hang, for the timeout test.
///
/// Plain POSIX shell: CI's `/bin/sh` is dash, so nothing bash-only appears here.
fn shim(path: &Path, record: &Path, code: i32, sleep_secs: u32) -> PathBuf {
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n{}exit {code}\n",
        record.display(),
        if sleep_secs > 0 {
            format!("sleep {sleep_secs}\n")
        } else {
            String::new()
        }
    );
    write_executable(path, body)
}

fn recorded(record: &Path) -> Vec<String> {
    std::fs::read_to_string(record)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// The recorded commands that CHANGE something: everything but `launchctl print` and
/// `print-disabled`. The sentinel looks at the bridge's label before it restarts it, so a test
/// that counts bridge restarts counts these.
fn changes(record: &Path) -> Vec<String> {
    let mut lines = recorded(record);
    lines.retain(|l| !l.starts_with("print ") && !l.starts_with("print-disabled "));
    lines
}

// ---- The fake bridge ------------------------------------------------------------------

#[derive(Clone)]
struct FakeBridge {
    schedule: Value,
    fired: Arc<std::sync::Mutex<Vec<String>>>,
}

async fn fake_health(
    State(_): State<FakeBridge>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    // THE REAL FUNCTION. Every bridge route calls exactly this, so a token refused here is a
    // token refused by the bridge.
    check_auth(&headers, BRIDGE_TOKEN)?;
    Ok(Json(json!({ "ok": true, "version": "0.93.0-fake" })))
}

async fn fake_schedule(
    State(fb): State<FakeBridge>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    check_auth(&headers, BRIDGE_TOKEN)?;
    Ok(Json(fb.schedule.clone()))
}

async fn fake_fire(
    State(fb): State<FakeBridge>,
    axum::extract::Path(id): axum::extract::Path<String>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
    check_auth(&headers, BRIDGE_TOKEN)?;
    fb.fired.lock().unwrap().push(id.clone());
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "chain": [id], "started_ms": 1 })),
    ))
}

/// Start the fake bridge on an ephemeral loopback port. Returns its base URL and the shared
/// record of what it was asked to fire.
async fn start_fake_bridge(schedule: Value) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    let fired = Arc::new(std::sync::Mutex::new(Vec::new()));
    let state = FakeBridge {
        schedule,
        fired: fired.clone(),
    };
    let app = Router::new()
        .route("/health", get(fake_health))
        .route("/jesse/schedule", get(fake_schedule))
        .route("/jesse/schedule/:id/fire", post(fake_fire))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), fired)
}

// ---- Config -----------------------------------------------------------------------------

/// A sentinel wired entirely to the scratch directory. Every external binary is `None` unless
/// a test hands it a shim, so no test can accidentally reach the real host.
fn config(sc: &Scratch, bridge_url: &str) -> SentinelConfig {
    let mut labels = std::collections::HashMap::new();
    for slot in SERVICE_SLOTS {
        labels.insert(slot, format!("com.example.test-{}", slot.slug()));
    }
    SentinelConfig {
        bind: "127.0.0.1".to_string(),
        port: DEFAULT_SENTINEL_PORT,
        token: SENTINEL_TOKEN.to_string(),
        bridge_token: Some(BRIDGE_TOKEN.to_string()),
        bridge_url: bridge_url.to_string(),
        state_dir: sc.path("state"),
        bridge_plist: None,
        uid: 501,
        labels,
        bins: Bins::default(),
        child_path: None,
        vault_repo: sc.path("vault"),
        bridge_state_dir: sc.path("bridge-state"),
        autocommit_log: None,
        ledger: sc.path("ledger.jsonl"),
        device_json: sc.path("device.json"),
        deploy_clone: sc.path("deploy/jesse-app"),
        bin_dir: sc.path("bin"),
        github_token: None,
        // Nothing listens here, so a test that forgot to point at the fake API fails loudly
        // rather than asking the real GitHub about a real commit.
        github_api: "http://127.0.0.1:1".to_string(),
        github_repo: "example/example".to_string(),
        ci_job: "bridge".to_string(),
        deploy_health_timeout: Duration::from_secs(90),
        codesign_identity: None,
        load_timing: LoadTiming::default(),
    }
}

async fn call(app: Router, method: &str, path: &str, token: Option<&str>) -> (u16, Value) {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 22)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

// ---- The tests ----------------------------------------------------------------------------

/// THE WATCHDOG'S CENTRAL RULE, end to end: three missed health checks buy one kickstart, and
/// the budget stops it at more than five in an hour.
///
/// Driven by calling `tick` directly rather than by waiting out sixty-second sleeps. The rule
/// is stated in TICKS ("three consecutive ticks"), so counting ticks tests exactly what was
/// specified, and the rolling-hour window is real wall-clock time that a test running in
/// seconds cannot fall out of.
#[tokio::test]
async fn watchdog_kickstarts_after_three_misses_then_gives_up() {
    let sc = Scratch::new("watchdog");
    let record = sc.path("launchctl.log");
    let launchctl = shim(&sc.path("launchctl"), &record, 0, 0);

    // A bridge URL nothing is listening on: every /health is a connection refusal, which is
    // the outage this rule exists for.
    let mut cfg = config(&sc, "http://127.0.0.1:1");
    cfg.bins.launchctl = Some(launchctl);
    let expected_target = format!("kickstart -k gui/501/{}", cfg.label(ServiceSlot::Bridge));
    let sen = Sentinel::new(cfg, None);

    // Two misses buy nothing at all — the three-tick floor is what keeps one dropped
    // connection from restarting the bridge.
    tick(&sen).await;
    tick(&sen).await;
    assert!(
        changes(&record).is_empty(),
        "two missed checks must not restart anything: {:?}",
        changes(&record)
    );
    assert_eq!(sen.state.lock().unwrap().bridge_misses, 2);

    // The third buys exactly one.
    tick(&sen).await;
    assert_eq!(changes(&record).len(), 1);
    assert_eq!(changes(&record)[0], expected_target);
    // …and the counter resets, so the next one is three ticks away rather than immediate.
    assert_eq!(sen.state.lock().unwrap().bridge_misses, 0);

    // Six kickstarts is 18 ticks. The sixth is what spends the budget (strictly MORE than
    // five in the hour), so run to there and then keep going.
    for _ in 3..18 {
        tick(&sen).await;
    }
    assert_eq!(
        changes(&record).len(),
        MAX_KICKSTARTS_PER_HOUR + 1,
        "one kickstart per three misses, up to and including the one that spends the budget"
    );
    assert!(
        sen.state.lock().unwrap().bridge_gave_up_ms.is_none(),
        "the budget is not spent until MORE than five have happened in the hour"
    );

    // Everything past that point restarts nothing, however long the bridge stays down.
    for _ in 0..12 {
        tick(&sen).await;
    }
    assert_eq!(
        changes(&record).len(),
        MAX_KICKSTARTS_PER_HOUR + 1,
        "the watchdog must STOP: a bridge that died six times in an hour is not fixed by a \
         seventh restart"
    );
    let st = sen.state.lock().unwrap();
    assert!(st.bridge_gave_up_ms.is_some(), "the give-up is recorded");
    assert!(
        st.bridge_last_error.is_some(),
        "and so is the error the alert has to name"
    );
    drop(st);

    // The give-up survives the sentinel's own restart: a fresh process reading state.json
    // must not start kickstarting again from zero.
    let reloaded = Sentinel::new(config(&sc, "http://127.0.0.1:1"), None);
    let st = reloaded.state.lock().unwrap();
    assert!(st.bridge_gave_up_ms.is_some());
    assert_eq!(st.kickstarts.len(), MAX_KICKSTARTS_PER_HOUR + 1);
}

/// The watchdog takes the SAME single-flight permit the HTTP verbs take.
///
/// Without this, the watchdog is the one caller able to run a second mutating verb while an
/// operator's is in flight — an automatic `kickstart -k` landing in the middle of a hand-run
/// `reload-env` is exactly the double restart the lock exists to prevent.
#[tokio::test]
async fn the_watchdog_waits_for_an_operator_verb_in_flight() {
    let sc = Scratch::new("singleflight");
    let record = sc.path("launchctl.log");
    let launchctl = shim(&sc.path("launchctl"), &record, 0, 0);
    let mut cfg = config(&sc, "http://127.0.0.1:1");
    cfg.bins.launchctl = Some(launchctl);
    let sen = Sentinel::new(cfg, None);

    // Two misses, so the next tick is the one that would kickstart.
    tick(&sen).await;
    tick(&sen).await;
    assert!(changes(&record).is_empty());

    // Hold the permit, as a long-running operator verb would.
    let held = sen.verb_lock.lock().await;
    let bg = tokio::spawn({
        let sen = sen.clone();
        async move { tick(&sen).await }
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        changes(&record).is_empty(),
        "the watchdog must not restart anything while a verb holds the permit: {:?}",
        changes(&record)
    );

    // Released — and the tick then does exactly the one thing it was waiting to do.
    drop(held);
    bg.await.unwrap();
    assert_eq!(changes(&record).len(), 1, "{:?}", changes(&record));
}

/// A healthy bridge is never restarted, and a bridge that RECOVERS clears the give-up.
#[tokio::test]
async fn watchdog_leaves_a_healthy_bridge_alone() {
    let sc = Scratch::new("healthy");
    let record = sc.path("launchctl.log");
    let launchctl = shim(&sc.path("launchctl"), &record, 0, 0);
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;

    let mut cfg = config(&sc, &url);
    cfg.bins.launchctl = Some(launchctl);
    let sen = Sentinel::new(cfg, None);
    for _ in 0..6 {
        tick(&sen).await;
    }
    assert!(
        recorded(&record).is_empty(),
        "a bridge answering /health must never be kickstarted: {:?}",
        recorded(&record)
    );
    assert_eq!(sen.state.lock().unwrap().bridge_misses, 0);
}

// ---- Tailscale ---------------------------------------------------------------------------

const TS_ONLINE: &str = r#"{"Self":{"Online":true,"TailscaleIPs":["100.64.0.1"]}}"#;
const TS_OFFLINE: &str = r#"{"Self":{"Online":false,"TailscaleIPs":[]}}"#;
const TS_GUI_FAILURE: &str =
    "The Tailscale GUI failed to start: The operation could not be completed. \
     (Tailscale.CLIError error 3.)";

/// A fake `tailscale` that records its argv, exits 0 to anything but `status`, and answers
/// `status` with `status_stdout` and exit 0.
///
/// `app_bundle` makes it answer the way the Mac App Store bundle does when a launchd job runs
/// it without a shell: the GUI-failure line, unless the probe's own `TERM_PROGRAM` reached it.
/// It checks the exact value rather than "any `TERM`", so it cannot pass on a `TERM` the test
/// runner inherited from its terminal.
fn tailscale_shim(path: &Path, record: &Path, status_stdout: &str, app_bundle: bool) -> PathBuf {
    let gate = if app_bundle {
        format!(
            "if [ \"$TERM_PROGRAM\" != 'jesse-sentinel' ]; then printf '%s\\n' '{TS_GUI_FAILURE}'; \
             exit 0; fi\n"
        )
    } else {
        String::new()
    };
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n[ \"$1\" = status ] || exit 0\n{gate}\
         printf '%s\\n' '{status_stdout}'\nexit 0\n",
        record.display(),
    );
    write_executable(path, body)
}

/// The probe runs the app-bundle CLI in CLI mode: through the real spawn path, the fake only
/// answers with status JSON when the probe's pinned environment reached it.
#[tokio::test]
async fn tailscale_probe_runs_the_app_bundle_cli_in_cli_mode() {
    let sc = Scratch::new("ts-cli-mode");
    let record = sc.path("tailscale.log");
    let mut cfg = config(&sc, "http://127.0.0.1:1");
    cfg.bins.tailscale = Some(tailscale_shim(
        &sc.path("tailscale"),
        &record,
        TS_ONLINE,
        true,
    ));
    let sen = Sentinel::new(cfg, None);
    let p = probe_tailscale(&sen).await;
    assert_eq!(p.state, ProbeState::Ok, "{:?}", p.error);
    assert_eq!(p.detail["online"], json!(true));
    assert_eq!(recorded(&record), vec!["status --json".to_string()]);
}

/// THE ARTIFACT NEVER ARMS THE WATCHDOG. When the CLI exits 0 with the GUI-failure line, the
/// probe is `unknown` and quotes it, the outage clock does not start, and — even with a clock
/// already past `TAILSCALE_DOWN_MS` — `tailscale up` is never run.
#[tokio::test]
async fn the_gui_failure_line_never_arms_tailscale_up() {
    let sc = Scratch::new("ts-artifact");
    let record = sc.path("tailscale.log");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let mut cfg = config(&sc, &url);
    cfg.bins.tailscale = Some(tailscale_shim(
        &sc.path("tailscale"),
        &record,
        TS_GUI_FAILURE,
        false,
    ));
    let sen = Sentinel::new(cfg, None);

    let p = probe_tailscale(&sen).await;
    assert_eq!(p.state, ProbeState::Unknown, "{:?}", p.error);
    let err = p.error.unwrap_or_default();
    assert!(
        err.contains("tailscale said: The Tailscale GUI failed to start:"),
        "{err}"
    );

    tick(&sen).await;
    assert!(
        sen.state.lock().unwrap().tailscale_down_since_ms.is_none(),
        "the GUI-failure line must not start the outage clock"
    );

    sen.state.lock().unwrap().tailscale_down_since_ms = Some(now_ms() - TAILSCALE_DOWN_MS - 60_000);
    for _ in 0..3 {
        tick(&sen).await;
    }
    let calls = recorded(&record);
    assert!(
        calls.iter().all(|c| c == "status --json"),
        "only `status --json` may run: {calls:?}"
    );
    assert!(sen.state.lock().unwrap().tailscale_up_ms.is_none());
}

/// …and a REAL outage still acts: status JSON with `Self.Online` false, past
/// `TAILSCALE_DOWN_MS`, runs `tailscale up` exactly once. This is also the control for the
/// test above — the seeded clock is what makes `up` due.
#[tokio::test]
async fn an_offline_node_still_runs_tailscale_up_once() {
    let sc = Scratch::new("ts-offline");
    let record = sc.path("tailscale.log");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let mut cfg = config(&sc, &url);
    cfg.bins.tailscale = Some(tailscale_shim(
        &sc.path("tailscale"),
        &record,
        TS_OFFLINE,
        false,
    ));
    let sen = Sentinel::new(cfg, None);

    tick(&sen).await;
    assert!(
        sen.state.lock().unwrap().tailscale_down_since_ms.is_some(),
        "an offline node starts the outage clock"
    );

    sen.state.lock().unwrap().tailscale_down_since_ms = Some(now_ms() - TAILSCALE_DOWN_MS - 60_000);
    for _ in 0..3 {
        tick(&sen).await;
    }
    let ups = recorded(&record).iter().filter(|c| *c == "up").count();
    assert_eq!(ups, 1, "{:?}", recorded(&record));
    assert!(sen.state.lock().unwrap().tailscale_up_ms.is_some());
}

/// THE TOKEN BOUNDARY, in both directions.
#[tokio::test]
async fn the_two_tokens_are_disjoint_in_both_directions() {
    let sc = Scratch::new("tokens");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let sen = Sentinel::new(config(&sc, &url), None);

    // The BRIDGE's token buys nothing on the sentinel. This is the direction that matters
    // most: the bridge token travels on every request the phone makes, so if it also opened
    // `launchctl kickstart` a single leak would hand over the machine.
    let (status, _) = call(
        sentinel_app(sen.clone()),
        "GET",
        "/sentinel/status",
        Some(BRIDGE_TOKEN),
    )
    .await;
    assert_eq!(status, 401);

    // And the SENTINEL's token buys nothing on the bridge — checked against the bridge's own
    // `check_auth`, over a real socket.
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{url}/health"))
        .bearer_auth(SENTINEL_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);

    // Each one works on its own service, so the test is not vacuously passing on a broken
    // fixture.
    let (status, _) = call(
        sentinel_app(sen.clone()),
        "GET",
        "/sentinel/status",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 200);
    let resp = client
        .get(format!("{url}/health"))
        .bearer_auth(BRIDGE_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
}

/// The unlock verb's two refusals, which are the whole safety of it.
#[tokio::test]
async fn unlock_refuses_a_young_lock_and_a_live_git() {
    let sc = Scratch::new("unlock");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let git_dir = sc.path("vault/.git");
    std::fs::create_dir_all(&git_dir).unwrap();
    let lock = git_dir.join("index.lock");

    let record = sc.path("shims.log");
    let launchctl = shim(&sc.path("launchctl"), &record, 0, 0);
    // pgrep exiting 0 means "a git process matched" — the lock is live.
    let pgrep_live = shim(&sc.path("pgrep-live"), &record, 0, 0);
    // pgrep exiting 1 means "no match", the only outcome that permits the delete.
    let pgrep_none = shim(&sc.path("pgrep-none"), &record, 1, 0);

    // 1) NO LOCK AT ALL — a 409 that says so, rather than a cheerful 200 for work not done.
    let mut cfg = config(&sc, &url);
    cfg.bins.launchctl = Some(launchctl.clone());
    cfg.bins.pgrep = Some(pgrep_none.clone());
    let sen = Sentinel::new(cfg, None);
    let (status, body) = call(
        sentinel_app(sen.clone()),
        "POST",
        "/sentinel/git/unlock",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(body["removed"], json!(false));
    assert!(body["reason"].as_str().unwrap().contains("no index.lock"));

    // 2) A YOUNG LOCK — freshly created, so it is presumed live and must survive.
    std::fs::write(&lock, b"").unwrap();
    let (status, body) = call(
        sentinel_app(sen.clone()),
        "POST",
        "/sentinel/git/unlock",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 409);
    assert!(
        body["reason"].as_str().unwrap().contains("presumed live"),
        "{body}"
    );
    assert!(lock.exists(), "a young lock must NOT be deleted");

    // 3) AN OLD LOCK, BUT GIT IS RUNNING. Backdate the file past the floor and let pgrep
    //    report a match: deleting the lock now would corrupt whatever git is holding it.
    backdate(&lock, Duration::from_secs(3600));
    let mut cfg = config(&sc, &url);
    cfg.bins.launchctl = Some(launchctl.clone());
    cfg.bins.pgrep = Some(pgrep_live);
    let sen_live = Sentinel::new(cfg, None);
    let (status, body) = call(
        sentinel_app(sen_live),
        "POST",
        "/sentinel/git/unlock",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 409);
    assert!(
        body["reason"]
            .as_str()
            .unwrap()
            .contains("git process is running"),
        "{body}"
    );
    assert!(
        lock.exists(),
        "a lock held by a live git must NOT be deleted"
    );

    // 4) OLD, AND NO GIT — the one case that removes it, and it kicks the autocommit after.
    let (status, body) = call(
        sentinel_app(sen.clone()),
        "POST",
        "/sentinel/git/unlock",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["removed"], json!(true));
    assert!(!lock.exists());
    assert!(
        recorded(&record)
            .iter()
            .any(|l| l.starts_with("kickstart -k gui/501/com.example.test-autocommit")),
        "the autocommit is kicked so the vault publishes now: {:?}",
        recorded(&record)
    );
}

/// Set a file's mtime `ago` in the past, so an age-based rule can be tested without waiting.
fn backdate(path: &Path, ago: Duration) {
    let when = std::time::SystemTime::now() - ago;
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_modified(when).unwrap();
}

/// A proxy verb forwards only ids the bridge itself knows.
#[tokio::test]
async fn proxy_verbs_reject_an_id_the_schedule_does_not_have() {
    let sc = Scratch::new("proxy");
    let (url, fired) = start_fake_bridge(json!({
        "jobs": [ { "id": "nightly" }, { "id": "morning-routine" } ]
    }))
    .await;
    let sen = Sentinel::new(config(&sc, &url), None);

    // An id that is not in the schedule is a 404 from the SENTINEL, and the bridge is never
    // asked to fire anything.
    let (status, body) = call(
        sentinel_app(sen.clone()),
        "POST",
        "/sentinel/jobs/not-a-job/fire",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 404);
    assert!(body["error"].as_str().unwrap().contains("not-a-job"));
    assert!(fired.lock().unwrap().is_empty());

    // An id outside the alphabet never even reaches the schedule lookup.
    let (status, _) = call(
        sentinel_app(sen.clone()),
        "POST",
        "/sentinel/jobs/..%2Fhealth/fire",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 400);
    assert!(fired.lock().unwrap().is_empty());

    // A real id is forwarded, and the bridge's own 202 is passed through rather than
    // rewritten.
    let (status, body) = call(
        sentinel_app(sen),
        "POST",
        "/sentinel/jobs/nightly/fire",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 202, "{body}");
    assert_eq!(body["bridge_status"], json!(202));
    assert_eq!(*fired.lock().unwrap(), vec!["nightly".to_string()]);
}

/// `GET /sentinel/status` answers even when a probe is wedged.
#[tokio::test]
async fn status_degrades_a_hung_probe_to_unknown_and_still_answers() {
    let sc = Scratch::new("hung");
    let record = sc.path("launchctl.log");
    // A `launchctl` that never returns. The services probe is the one that shells out four
    // times, so this is the worst case for the whole document.
    let launchctl = shim(&sc.path("launchctl"), &record, 0, 300);
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let mut cfg = config(&sc, &url);
    cfg.bins.launchctl = Some(launchctl);
    let sen = Sentinel::new(cfg, None);

    let started = Instant::now();
    let (status, body) = call(
        sentinel_app(sen),
        "GET",
        "/sentinel/status",
        Some(SENTINEL_TOKEN),
    )
    .await;
    let took = started.elapsed();
    assert_eq!(status, 200);
    // The hung subsystem costs ONE `unknown` field…
    assert_eq!(body["services"]["ok"], Value::Null);
    assert_eq!(body["services"]["state"], json!("unknown"));
    // …and everything else still answers, which is the point of running them concurrently.
    assert_eq!(body["bridge"]["ok"], json!(true));
    assert_eq!(
        body["bridge"]["detail"]["health"]["version"],
        json!("0.93.0-fake")
    );
    assert_eq!(
        body["sentinel"]["version"],
        json!(env!("CARGO_PKG_VERSION"))
    );
    // The whole document lands in about one probe timeout, not four of them in series.
    assert!(
        took < Duration::from_secs(15),
        "status took {took:?} — a wedged probe must not hang the one request an operator has"
    );
}

/// The services check passes on a machine where the retired miniserve diet dashboard has been
/// unloaded. Before its removal the probe asked `launchctl` about that label on every status
/// read, so once the job was gone the check would have reported "one or more services are not
/// loaded" forever. The shim answers for any label EXCEPT the retired one, exactly as launchd
/// would after the job is booted out: the check must never ask about it, and must be green.
#[tokio::test]
async fn services_check_passes_with_only_the_four_remaining_jobs_loaded() {
    let sc = Scratch::new("four");
    let record = sc.path("launchctl.log");
    let launchctl = sc.path("launchctl");
    write_executable(
        &launchctl,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n\
             case \"$*\" in *miniserve*) echo 'Could not find service' >&2; exit 113;; esac\n\
             printf '%s = {{\\n\\tstate = running\\n\\tpid = 4242\\n\\truns = 1\\n}}\\n' \"$2\"\n",
            record.display()
        ),
    );
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let mut cfg = config(&sc, &url);
    cfg.bins.launchctl = Some(launchctl);
    let sen = Sentinel::new(cfg, None);

    let (status, body) = call(
        sentinel_app(sen),
        "GET",
        "/sentinel/status",
        Some(SENTINEL_TOKEN),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["services"]["ok"], json!(true), "{}", body["services"]);
    assert_eq!(body["services"]["state"], json!("ok"));
    assert_eq!(body["services"]["error"], Value::Null);
    let mut slugs: Vec<&str> = body["services"]["detail"]
        .as_object()
        .expect("services detail is an object")
        .keys()
        .map(String::as_str)
        .collect();
    slugs.sort();
    assert_eq!(
        slugs,
        vec!["autocommit", "bridge", "lock-reaper", "qmd-update"]
    );
    for slug in &slugs {
        assert_eq!(
            body["services"]["detail"][slug]["state"],
            json!("running"),
            "{slug}"
        );
    }
    // Exactly one `launchctl print` per remaining slot, and none for the retired label.
    let lines = recorded(&record);
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines.iter().all(|l| l.starts_with("print gui/501/")));
    assert!(!lines.iter().any(|l| l.contains("miniserve")), "{lines:?}");
}

/// Every restart verb addresses the CONFIGURED label for its slot, and nothing else.
#[tokio::test]
async fn each_restart_verb_targets_its_own_label() {
    let sc = Scratch::new("restart");
    let record = sc.path("launchctl.log");
    let launchctl = shim(&sc.path("launchctl"), &record, 0, 0);
    // A bridge URL nothing answers, so the bridge restart's health poll fails fast rather
    // than waiting out its window… which it would do for 60 s. Only the non-bridge slots are
    // exercised here for that reason; the bridge's own path is covered by the watchdog test.
    let mut cfg = config(&sc, "http://127.0.0.1:1");
    cfg.bins.launchctl = Some(launchctl);
    let labels: Vec<(ServiceSlot, String)> = SERVICE_SLOTS
        .into_iter()
        .filter(|s| *s != ServiceSlot::Bridge)
        .map(|s| (s, cfg.label(s).to_string()))
        .collect();
    let sen = Sentinel::new(cfg, None);

    for (slot, label) in &labels {
        let (status, body) = call(
            sentinel_app(sen.clone()),
            "POST",
            &format!("/sentinel/restart/{}", slot.slug()),
            Some(SENTINEL_TOKEN),
        )
        .await;
        assert_eq!(status, 200, "{} → {body}", slot.slug());
        assert_eq!(body["label"], json!(label));
        // A non-bridge restart makes no health claim: there is nothing to poll.
        assert_eq!(body["healthy"], Value::Null);
    }
    let lines = recorded(&record);
    assert_eq!(lines.len(), labels.len());
    for (_, label) in &labels {
        assert!(
            lines.contains(&format!("kickstart -k gui/501/{label}")),
            "no kickstart for {label} in {lines:?}"
        );
    }
    // The audit trail records every one of them, and carries no token.
    let audit = std::fs::read_to_string(sc.path("state/sentinel.log")).unwrap();
    for (slot, _) in &labels {
        assert!(
            audit.contains(&format!("restart/{}", slot.slug())),
            "{audit}"
        );
    }
    assert!(!audit.contains(SENTINEL_TOKEN), "{audit}");
    assert!(!audit.contains(BRIDGE_TOKEN), "{audit}");
}

// ---- An unloaded bridge (DJ83) ===========================================================
//
// These need a `launchctl` that REMEMBERS: `bootout` unloads the label, `bootstrap` loads it,
// `print` answers 113 for a label that is not loaded and `kickstart` refuses one. The one-line
// recording shim above answers 0 to everything, which is a launchd in which the failure these
// tests are about cannot happen.

/// A stateful fake launchd. Its state is files in one directory, so a test sets the scene by
/// writing them and reads the outcome the same way.
struct FakeLaunchd {
    dir: PathBuf,
    bin: PathBuf,
}

/// The line `launchctl` prints for the race: a `bootstrap` during an unfinished teardown.
const EIO: &str = "Bootstrap failed: 5: Input/output error";

impl FakeLaunchd {
    fn new(sc: &Scratch, loaded: bool) -> FakeLaunchd {
        let dir = sc.path("launchd");
        std::fs::create_dir_all(&dir).unwrap();
        let label = "com.example.test-bridge";
        // POSIX shell only. `take NAME` consumes one from the counter file NAME, and fails
        // when it is empty or absent.
        let body = format!(
            r#"#!/bin/sh
d='{dir}'
printf '%s\n' "$*" >> "$d/record"
take() {{
  n=$(cat "$d/$1" 2>/dev/null || echo 0)
  [ "$n" -gt 0 ] || return 1
  echo $((n - 1)) > "$d/$1"
}}
missing() {{
  echo 'Could not find service "{label}" in domain for user gui: 501' >&2
  exit 113
}}
case "$1" in
print)
  [ -e "$d/print-hangs" ] && exec sleep 5
  [ -e "$d/print-errors" ] && {{ echo 'Bad request.' >&2; exit 64; }}
  [ -e "$d/loaded" ] && [ -e "$d/print-errors-once-loaded" ] && {{ echo 'Bad request.' >&2; exit 64; }}
  if [ -e "$d/loaded" ] || take linger; then
    printf '%s = {{\n\tstate = running\n}}\n' "$2"
    exit 0
  fi
  missing ;;
print-disabled)
  [ -e "$d/print-disabled-errors" ] && {{ echo 'Bad request.' >&2; exit 64; }}
  printf '\n\tdisabled services = {{\n\t\t"com.example.other" => disabled\n'
  if [ -e "$d/disabled" ]; then w=disabled; else w=enabled; fi
  printf '\t\t"{label}" => %s\n\t}}\n' "$w" ;;
bootout)
  [ -e "$d/loaded" ] || {{ echo 'Boot-out failed: 3: No such process' >&2; exit 3; }}
  rm "$d/loaded"
  if [ -e "$d/hold-bootout" ]; then
    while [ ! -e "$d/go" ]; do sleep 0.05; done
  fi ;;
bootstrap)
  [ -e "$d/bootstrap-hangs" ] && exec sleep 5
  if [ -e "$d/loaded" ] || [ -e "$d/disabled" ] || [ "$(cat "$d/linger" 2>/dev/null || echo 0)" -gt 0 ] || take bootstrap-failures; then
    echo '{EIO}' >&2
    exit 5
  fi
  : > "$d/loaded" ;;
kickstart)
  case "$3" in *test-bridge) [ -e "$d/loaded" ] || missing ;; esac ;;
esac
exit 0
"#,
            dir = dir.display(),
        );
        let bin = write_executable(&dir.join("launchctl"), body);
        let fake = FakeLaunchd { dir, bin };
        if loaded {
            fake.set("loaded", "");
        }
        fake
    }
    fn set(&self, name: &str, value: &str) {
        std::fs::write(self.dir.join(name), value).unwrap();
    }
    fn loaded(&self) -> bool {
        self.dir.join("loaded").exists()
    }
    /// How many times a subcommand ran.
    fn count(&self, subcommand: &str) -> usize {
        recorded(&self.dir.join("record"))
            .iter()
            .filter(|l| l.split(' ').next() == Some(subcommand))
            .count()
    }
    /// A config using this launchd and a bridge plist that exists. The plist carries a secret,
    /// so any test can assert that it never comes back out.
    fn config(&self, sc: &Scratch, bridge_url: &str) -> SentinelConfig {
        let mut cfg = config(sc, bridge_url);
        let plist = sc.path("bridge.plist");
        std::fs::write(&plist, format!("<string>{PLIST_SECRET}</string>")).unwrap();
        cfg.bins.launchctl = Some(self.bin.clone());
        cfg.bridge_plist = Some(plist);
        quick(&mut cfg);
        cfg
    }
}

const PLIST_SECRET: &str = "plist-secret-cccccccccccc";
const NO_BRIDGE: &str = "http://127.0.0.1:1";

/// The alert bodies a sentinel pushed, through a transport that records instead of sending.
#[derive(Clone, Default)]
struct Pushes(Arc<std::sync::Mutex<Vec<Value>>>);

impl jesse_bridge::ApnsTransport for Pushes {
    fn post(
        &self,
        req: jesse_bridge::ApnsRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<u16, String>> + Send>> {
        self.0
            .lock()
            .unwrap()
            .push(serde_json::from_slice(&req.payload).unwrap());
        Box::pin(async { Ok(200) })
    }
}

impl Pushes {
    fn sentinel(&self, cfg: SentinelConfig) -> Arc<Sentinel> {
        std::fs::write(&cfg.device_json, r#"{"token":"device"}"#).unwrap();
        let apns = jesse_bridge::ApnsClient {
            cfg: jesse_bridge::ApnsConfig {
                key_id: "K".to_string(),
                team_id: "T".to_string(),
                topic: "com.example.app".to_string(),
                host: "apns.invalid".to_string(),
            },
            pkcs8_der: Vec::new(),
            // Already minted, so no signing key is needed.
            jwt_cache: std::sync::Mutex::new(Some(("jwt".to_string(), Instant::now()))),
            transport: Arc::new(self.clone()),
        };
        Sentinel::new(cfg, Some(Arc::new(apns)))
    }
    /// `(kind, body)` of everything pushed so far.
    fn all(&self) -> Vec<(String, String)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["sentinel"]["kind"].as_str().unwrap().to_string(),
                    v["aps"]["alert"]["body"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }
}

async fn post_verb(sen: &Arc<Sentinel>, path: &str) -> (u16, Value) {
    call(
        sentinel_app(sen.clone()),
        "POST",
        path,
        Some(SENTINEL_TOKEN),
    )
    .await
}

fn audit_log(sc: &Scratch) -> String {
    std::fs::read_to_string(sc.path("state/sentinel.log")).unwrap_or_default()
}

async fn ticks(sen: &Arc<Sentinel>, n: usize) {
    for _ in 0..n {
        tick(sen).await;
    }
}

/// THE REGRESSION. launchd refuses the first two bootstraps with the error in the live log, as
/// it does while a teardown is unfinished, and the verb still ends with the bridge loaded.
#[tokio::test]
async fn reload_env_retries_a_bootstrap_that_raced_the_bootout() {
    let sc = Scratch::new("reload-race");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("bootstrap-failures", "2");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let sen = Sentinel::new(ld.config(&sc, &url), None);

    let (status, body) = post_verb(&sen, "/sentinel/bridge/reload-env").await;
    assert!(ld.loaded(), "the bridge was left unloaded: {status} {body}");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["booted_out"], json!(true));
    assert_eq!(body["bootstrapped"], json!(true));
    assert_eq!(body["healthy"], json!(true));
    assert_eq!(body["version"], json!("0.93.0-fake"));
    assert!(body["plist"].is_string(), "{body}");
    assert_eq!(body["attempts"], json!(3));
    assert_eq!(ld.count("bootstrap"), 3);
    assert!(!body.to_string().contains(PLIST_SECRET), "{body}");
}

/// `bootout` returned, but the label is still there: no bootstrap is tried until it is gone.
#[tokio::test]
async fn reload_env_waits_for_a_lingering_label_before_it_bootstraps() {
    let sc = Scratch::new("reload-linger");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("linger", "3");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let sen = Sentinel::new(ld.config(&sc, &url), None);

    let (status, body) = post_verb(&sen, "/sentinel/bridge/reload-env").await;
    assert_eq!(status, 200, "{body}");
    assert!(ld.loaded());
    // One bootstrap, so it was not spent on a teardown still in progress.
    assert_eq!(body["attempts"], json!(1));
    assert_eq!(ld.count("bootstrap"), 1);
}

/// A label that never goes away still has the OLD environment, and is not a success.
#[tokio::test]
async fn reload_env_reports_a_label_that_never_goes_away() {
    let sc = Scratch::new("reload-stuck");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("linger", "100000");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let sen = Sentinel::new(ld.config(&sc, &url), None);

    let (status, body) = post_verb(&sen, "/sentinel/bridge/reload-env").await;
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["bootstrapped"], json!(false));
    assert_eq!(body["attempts"], json!(0));
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("old environment is still loaded"), "{error}");
    assert_eq!(ld.count("bootstrap"), 0);
}

/// Every attempt fails: the answer says the bridge is down, and who is still trying.
#[tokio::test]
async fn reload_env_says_so_when_the_bridge_could_not_be_loaded() {
    let sc = Scratch::new("reload-fails");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("bootstrap-failures", "100000");
    let sen = Sentinel::new(ld.config(&sc, NO_BRIDGE), None);

    let (status, body) = post_verb(&sen, "/sentinel/bridge/reload-env").await;
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["booted_out"], json!(true));
    assert_eq!(body["bootstrapped"], json!(false));
    assert_eq!(body["bootout"], json!("ok"));
    let attempts = body["attempts"].as_u64().unwrap() as usize;
    assert!(attempts > 1, "{body}");
    assert_eq!(ld.count("bootstrap"), attempts);
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("the bridge is NOT loaded"), "{error}");
    assert!(error.contains("watchdog will keep trying"), "{error}");
    assert!(error.contains(EIO), "{error}");
    assert!(!body.to_string().contains(PLIST_SECRET), "{body}");
    assert!(!audit_log(&sc).contains(PLIST_SECRET));
}

/// A bootstrap that hangs is cut off at the deadline, not waited for.
#[tokio::test]
async fn reload_env_is_bounded_when_the_bootstrap_hangs() {
    let sc = Scratch::new("reload-hangs");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("bootstrap-hangs", "");
    let mut cfg = ld.config(&sc, NO_BRIDGE);
    cfg.load_timing.load_within = Duration::from_millis(500);
    let sen = Sentinel::new(cfg, None);

    let started = Instant::now();
    let (status, body) = post_verb(&sen, "/sentinel/bridge/reload-env").await;
    assert_eq!(status, 502, "{body}");
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("the bridge is NOT loaded"), "{error}");
    assert!(error.contains("timed out"), "{error}");
    // The fake hangs for 5 s, so anything under that was the deadline.
    let took = started.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
}

/// The health poll gets what the load left over, not a fresh minute: a bridge that is loaded
/// late and never answers still gets the phone its answer in time.
#[tokio::test]
async fn reload_env_ends_at_its_deadline_when_the_bridge_never_answers() {
    let sc = Scratch::new("reload-deadline");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("bootstrap-failures", "1");
    let mut cfg = ld.config(&sc, NO_BRIDGE);
    // Most of the deadline goes on the pause between the two bootstraps.
    cfg.load_timing.retry_wait = Duration::from_millis(1500);
    cfg.load_timing.reload_within = Duration::from_secs(2);
    let sen = Sentinel::new(cfg, None);

    let started = Instant::now();
    let answer = tokio::time::timeout(
        Duration::from_secs(8),
        post_verb(&sen, "/sentinel/bridge/reload-env"),
    )
    .await;
    let took = started.elapsed();
    let (status, body) = answer.expect("the health poll ran past the reload's deadline");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["attempts"], json!(2));
    assert_eq!(body["bootstrapped"], json!(true));
    assert_eq!(body["healthy"], json!(false));
    assert!(ld.loaded());
    assert!(took >= Duration::from_millis(1500), "{took:?}");
}

/// Booting out a disabled label would leave nothing launchd is willing to load again.
#[tokio::test]
async fn reload_env_refuses_a_disabled_label_before_it_unloads_anything() {
    let sc = Scratch::new("reload-disabled");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("disabled", "");
    let sen = Sentinel::new(ld.config(&sc, NO_BRIDGE), None);

    let (status, body) = post_verb(&sen, "/sentinel/bridge/reload-env").await;
    assert_eq!(status, 409, "{body}");
    assert!(body["error"].as_str().unwrap().contains("launchctl enable"));
    assert!(ld.loaded());
    assert_eq!(ld.count("bootout"), 0);
}

/// Not knowing whether the label is disabled is not permission to boot it out.
#[tokio::test]
async fn reload_env_unloads_nothing_when_it_cannot_tell_whether_the_label_is_disabled() {
    let sc = Scratch::new("reload-disabled-unknown");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("disabled", "");
    ld.set("print-disabled-errors", "");
    let sen = Sentinel::new(ld.config(&sc, NO_BRIDGE), None);

    let (status, body) = post_verb(&sen, "/sentinel/bridge/reload-env").await;
    assert!(ld.loaded(), "the bridge was unloaded: {status} {body}");
    assert_eq!(status, 502, "{body}");
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("nothing was unloaded"), "{error}");
    assert_eq!(ld.count("bootout"), 0);
}

/// THE LOST CLIENT. A phone that drops the connection between the `bootout` and the
/// `bootstrap` must not leave the bridge unloaded. A real socket and a real server: whether
/// the handler is dropped is the server's behaviour, not something the router alone shows.
#[tokio::test]
async fn a_client_that_disconnects_after_the_bootout_still_gets_the_bridge_loaded() {
    use tokio::io::AsyncWriteExt;
    let sc = Scratch::new("reload-disconnect");
    let ld = FakeLaunchd::new(&sc, true);
    ld.set("hold-bootout", "");
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let sen = Sentinel::new(ld.config(&sc, &url), None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = sentinel_app(sen.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
    client
        .write_all(
            format!(
                "POST /sentinel/bridge/reload-env HTTP/1.1\r\nHost: x\r\n\
                 Authorization: Bearer {SENTINEL_TOKEN}\r\nContent-Length: 0\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    wait_for("the bootout", || !ld.loaded()).await;
    drop(client);
    // Long enough for the server to notice, and only then does the bootout return.
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The verb is still running, so it still holds the permit.
    assert!(sen.verb_lock.try_lock().is_err());
    ld.set("go", "");

    wait_for("the bridge to be loaded again", || ld.loaded()).await;
    // The audit line is written too, although nobody was there to read the answer.
    wait_for("the audit line", || {
        audit_log(&sc).contains("bridge/reload-env ok 200")
    })
    .await;
}

async fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The watchdog loads a bridge that is not loaded, on the third miss, and says so at once.
#[tokio::test]
async fn the_watchdog_loads_an_unloaded_bridge_and_alerts() {
    let sc = Scratch::new("wd-load");
    let ld = FakeLaunchd::new(&sc, false);
    ld.set("bootstrap-failures", "1");
    let pushes = Pushes::default();
    let sen = pushes.sentinel(ld.config(&sc, NO_BRIDGE));

    ticks(&sen, 2).await;
    assert!(!ld.loaded(), "two misses must change nothing");
    ticks(&sen, 1).await;
    assert!(ld.loaded());
    assert_eq!(ld.count("kickstart"), 0);
    assert!(audit_log(&sc).contains("watchdog load/bridge ok"));
    // The same hourly budget as a kickstart.
    assert_eq!(sen.state.lock().unwrap().kickstarts.len(), 1);
    let all = pushes.all();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].0, "bridge-down");
    assert!(all[0].1.contains("was not loaded"), "{all:?}");
    assert!(all[0].1.contains("loaded it"), "{all:?}");
}

/// A load that fails is reported on the first try, not when the budget is spent; the budget
/// still ends the attempts, and the dedupe window still holds the alerts to one.
#[tokio::test]
async fn a_failed_load_alerts_at_once_and_spends_the_same_budget() {
    let sc = Scratch::new("wd-load-fails");
    let ld = FakeLaunchd::new(&sc, false);
    ld.set("bootstrap-failures", "100000");
    let pushes = Pushes::default();
    let sen = pushes.sentinel(ld.config(&sc, NO_BRIDGE));

    ticks(&sen, 3).await;
    let all = pushes.all();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].1.contains("could not load it"), "{all:?}");
    assert!(all[0].1.contains(EIO), "{all:?}");

    ticks(&sen, 3 * MAX_KICKSTARTS_PER_HOUR).await;
    let spent = ld.count("bootstrap");
    let looked = ld.count("print");
    ticks(&sen, 6).await;
    assert_eq!(ld.count("bootstrap"), spent, "the budget must stop it");
    // Nothing can be restarted and the alert was already sent, so nothing is asked either.
    assert_eq!(ld.count("print"), looked);
    assert_eq!(audit_log(&sc).matches("load/bridge").count(), 6);
    assert_eq!(pushes.all().len(), 1);
}

/// The bootstrap worked and only the look afterwards failed: the alert says that it does not
/// know, not that the load failed.
#[tokio::test]
async fn an_unconfirmed_load_is_not_reported_as_a_failed_one() {
    let sc = Scratch::new("wd-unconfirmed");
    let ld = FakeLaunchd::new(&sc, false);
    ld.set("print-errors-once-loaded", "");
    let pushes = Pushes::default();
    let sen = pushes.sentinel(ld.config(&sc, NO_BRIDGE));

    ticks(&sen, 3).await;
    assert!(ld.loaded());
    let all = pushes.all();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].1.contains("could not confirm"), "{all:?}");
    assert!(!all[0].1.contains("could not load"), "{all:?}");
}

/// Loaded but silent is the ordinary case, and still a kickstart with nothing pushed.
#[tokio::test]
async fn the_watchdog_still_kickstarts_a_loaded_but_silent_bridge() {
    let sc = Scratch::new("wd-kick");
    let ld = FakeLaunchd::new(&sc, true);
    let pushes = Pushes::default();
    let sen = pushes.sentinel(ld.config(&sc, NO_BRIDGE));

    ticks(&sen, 3).await;
    assert_eq!(ld.count("kickstart"), 1);
    assert_eq!(ld.count("bootstrap"), 0);
    assert!(audit_log(&sc).contains("watchdog restart/bridge ok"));
    assert!(pushes.all().is_empty(), "{:?}", pushes.all());
}

/// `launchctl disable` before `bootout` is how a person keeps the bridge down on purpose.
#[tokio::test]
async fn a_disabled_label_is_left_alone() {
    let sc = Scratch::new("wd-disabled");
    let ld = FakeLaunchd::new(&sc, false);
    ld.set("disabled", "");
    let pushes = Pushes::default();
    let sen = pushes.sentinel(ld.config(&sc, NO_BRIDGE));

    ticks(&sen, 9).await;
    assert_eq!(ld.count("bootstrap"), 0);
    assert_eq!(ld.count("kickstart"), 0);
    let all = pushes.all();
    assert_eq!(all.len(), 1, "once per window: {all:?}");
    assert!(all[0].1.contains("disabled"), "{all:?}");
    // Doing nothing costs no budget.
    assert!(sen.state.lock().unwrap().kickstarts.is_empty());
}

/// The button on the phone repairs an unloaded bridge.
#[tokio::test]
async fn restart_bridge_loads_an_unloaded_bridge() {
    let sc = Scratch::new("restart-load");
    let ld = FakeLaunchd::new(&sc, false);
    let (url, _) = start_fake_bridge(json!({ "jobs": [] })).await;
    let sen = Sentinel::new(ld.config(&sc, &url), None);

    let (status, body) = post_verb(&sen, "/sentinel/restart/bridge").await;
    assert_eq!(status, 200, "{body}");
    assert!(ld.loaded());
    assert_eq!(body["restarted"], json!(true));
    assert_eq!(body["healthy"], json!(true));
    assert_eq!(body["attempts"], json!(1));
    assert_eq!(ld.count("kickstart"), 0);

    // Loaded now, so a second press is the ordinary kickstart.
    let (status, body) = post_verb(&sen, "/sentinel/restart/bridge").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(ld.count("kickstart"), 1);
    assert_eq!(ld.count("bootstrap"), 1);
}

/// `launchctl print` that hangs, or fails for a reason other than "no such service", proves
/// nothing about the label: today's kickstart, never a bootstrap.
#[tokio::test]
async fn an_unknown_state_falls_back_to_kickstart() {
    for scene in ["print-hangs", "print-errors"] {
        let sc = Scratch::new(scene);
        let ld = FakeLaunchd::new(&sc, true);
        ld.set(scene, "");
        let mut cfg = ld.config(&sc, NO_BRIDGE);
        cfg.load_timing.print_limit = Duration::from_millis(300);
        let sen = Sentinel::new(cfg, None);
        ticks(&sen, 3).await;
        assert_eq!(ld.count("kickstart"), 1, "{scene}");
        assert_eq!(ld.count("bootstrap"), 0, "{scene}");
    }
}

/// With no plist configured nothing can load the bridge. The kickstart is still tried, and the
/// missing setting is named where a person will read it.
#[tokio::test]
async fn without_a_plist_the_missing_setting_is_named() {
    let sc = Scratch::new("no-plist");
    let ld = FakeLaunchd::new(&sc, false);
    let mut cfg = ld.config(&sc, NO_BRIDGE);
    cfg.bridge_plist = None;
    let pushes = Pushes::default();
    let sen = pushes.sentinel(cfg);

    ticks(&sen, 3).await;
    assert_eq!(ld.count("kickstart"), 1);
    let all = pushes.all();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].1.contains("JESSE_SENTINEL_BRIDGE_PLIST"), "{all:?}");

    let (status, body) = post_verb(&sen, "/sentinel/restart/bridge").await;
    assert_eq!(status, 502, "{body}");
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("JESSE_SENTINEL_BRIDGE_PLIST"), "{error}");
    assert_eq!(ld.count("kickstart"), 2);
}

/// Waits short enough for a test.
fn quick(cfg: &mut SentinelConfig) {
    cfg.load_timing = LoadTiming {
        gone_poll: Duration::from_millis(10),
        gone_within: Duration::from_secs(1),
        retry_wait: Duration::from_millis(10),
        max_attempts: 4,
        ..LoadTiming::default()
    };
}

// ---- The deploy pipeline ================================================================
//
// Four stand-ins, and between them nothing in this section touches a real launchd domain, a
// real GitHub, a real toolchain, or the real `~/.local/bin`:
//
//   * A REAL GIT REPOSITORY — a bare "origin" and a clone of it, built in the scratch
//     directory by actually running `git`. The ancestry rule is the safety property of this
//     whole feature ("only something merged into main is deployable"), and the only way to
//     test it honestly is to hand `git merge-base --is-ancestor` a commit that genuinely is
//     not on main. A mocked git would test the mock.
//
//   * A FAKE GITHUB API — an axum server on loopback answering the two endpoints the CI gate
//     reads, scripted per commit. `JESSE_SENTINEL_GITHUB_API` exists for exactly this.
//
//   * A `cargo` SHIM — a shell script that writes the three "binaries" into
//     `bridge/target/release/`, each one a script that prints a chosen version. That makes
//     the symlink chain executable end to end: the test runs `<bin dir>/jesse-bridge` and
//     sees which build it lands on.
//
//   * A FAKE BRIDGE WITH SCRIPTED HEALTH, keyed on how many times the `launchctl` shim has
//     been called. That is what lets one test say "after the deploy's restart it comes back
//     as the new version" and another say "it comes back as the old one, and after the
//     rollback's restart it does not come back at all".

use jesse_bridge::sentinel::{
    check_ci, embedded_deploy_bins, embedded_deploy_manifest, is_full_sha, prune_builds,
    resolve_bin, signing_identifier, DeployRecord, Previous, DEPLOY_BINS_MANIFEST, KEEP_BUILDS,
    LAUNCHERS_DIR,
};

/// The version the `cargo` shim's binaries print, and the version the fake bridge reports
/// after a successful restart.
const NEW_VERSION: &str = "0.94.0";
const OLD_VERSION: &str = "0.93.0";

// ---- git --------------------------------------------------------------------------------

/// Run a real `git`, isolated from whatever is in the developer's `~/.gitconfig` — a global
/// `commit.gpgsign` or `init.defaultBranch` would otherwise make this suite pass or fail
/// depending on whose laptop it is.
fn git_at(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git must be installed to run the deploy tests");
    assert!(
        out.status.success(),
        "git {args:?} in {} failed: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The two files a deploy READS OUT OF THE TREE: the version it must come back on, and the
/// binaries it is made of. `bins` is what makes the second one testable — a commit that names
/// a binary this build has never heard of is exactly the case the manifest exists for.
fn write_manifest(work: &Path, version: &str, bins: &[String]) {
    let dir = work.join("bridge");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"jesse-bridge\"\nversion = \"{version}\"\n\n[dependencies]\naxum = \"0.7\"\n"),
    )
    .unwrap();
    let list = bins
        .iter()
        .map(|b| format!("  \"{b}\",\n"))
        .collect::<String>();
    std::fs::write(
        dir.join(DEPLOY_BINS_MANIFEST),
        format!("bins = [\n{list}]\n"),
    )
    .unwrap();
    // Every world carries THIS build's launchers, as the real tree does, each a script that
    // prints the version of the commit it came from, so a link can be told apart from a hand
    // install. Written mode 644, so the stage phase's chmod is what makes it runnable.
    let launchers = &embedded_deploy_manifest().launchers;
    std::fs::create_dir_all(dir.join(LAUNCHERS_DIR)).unwrap();
    for name in launchers {
        std::fs::write(
            dir.join(LAUNCHERS_DIR).join(name),
            format!("#!/bin/sh\necho launcher {version}\n"),
        )
        .unwrap();
    }
    let list = launchers
        .iter()
        .map(|l| format!("  \"{l}\",\n"))
        .collect::<String>();
    let mut text = std::fs::read_to_string(dir.join(DEPLOY_BINS_MANIFEST)).unwrap();
    text.push_str(&format!("launchers = [\n{list}]\n"));
    std::fs::write(dir.join(DEPLOY_BINS_MANIFEST), text).unwrap();
}

/// A bare origin with `main` (two commits) and an unmerged `side` branch, plus a clone of it.
/// Returns `(clone, main head sha, side sha)`.
fn make_repo(sc: &Scratch, main_bins: &[String]) -> (PathBuf, String, String) {
    let origin = sc.path("origin.git");
    let work = sc.path("work");
    let clone = sc.path("deploy/jesse-app");
    std::fs::create_dir_all(&origin).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();

    git_at(&origin, &["init", "--bare", "--initial-branch=main", "."]);
    git_at(&work, &["init", "--initial-branch=main", "."]);

    write_manifest(&work, OLD_VERSION, embedded_deploy_bins());
    git_at(&work, &["add", "bridge/"]);
    git_at(&work, &["commit", "-m", "base"]);

    // A commit that was pushed but NEVER MERGED. This is the one the ancestry gate must
    // refuse, and it is a real commit on a real branch rather than an invented sha.
    git_at(&work, &["checkout", "-b", "side"]);
    write_manifest(&work, "9.9.9", embedded_deploy_bins());
    git_at(&work, &["commit", "-am", "unmerged work"]);
    let side = git_at(&work, &["rev-parse", "HEAD"]);

    git_at(&work, &["checkout", "main"]);
    write_manifest(&work, NEW_VERSION, main_bins);
    git_at(&work, &["add", "bridge/"]);
    git_at(&work, &["commit", "-m", "the release"]);
    let head = git_at(&work, &["rev-parse", "HEAD"]);

    git_at(
        &work,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    );
    git_at(&work, &["push", "-q", "origin", "main", "side"]);
    git_at(
        &sc.0,
        &[
            "clone",
            "-q",
            &origin.to_string_lossy(),
            &clone.to_string_lossy(),
        ],
    );
    (clone, head, side)
}

// ---- The fake GitHub --------------------------------------------------------------------

/// What CI says about one commit, in the four shapes the gate has to tell apart — plus the
/// fifth that looks green and is not: a workflow that succeeded without running our job.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ci {
    Green,
    Red,
    Pending,
    Absent,
    SuccessWithoutBridgeJob,
}

type GhScript = Arc<std::sync::Mutex<std::collections::HashMap<String, Ci>>>;

async fn gh_runs(
    State(script): State<GhScript>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<Value> {
    let sha = q.get("head_sha").cloned().unwrap_or_default();
    let ci = script
        .lock()
        .unwrap()
        .get(&sha)
        .copied()
        .unwrap_or(Ci::Absent);
    let runs = match ci {
        Ci::Absent => json!([]),
        Ci::Pending => json!([{"id": 30, "name": "CI", "status": "queued", "conclusion": null}]),
        Ci::Red => {
            json!([{"id": 20, "name": "CI", "status": "completed", "conclusion": "failure"}])
        }
        // The green case carries a second, still-running workflow beside the one that
        // passed: a commit normally has several, and "some other workflow has not finished"
        // must not hold up a deploy whose own job is green.
        Ci::Green => json!([
            {"id": 10, "name": "CI", "status": "completed", "conclusion": "success"},
            {"id": 11, "name": "ios-ci", "status": "in_progress", "conclusion": null},
        ]),
        Ci::SuccessWithoutBridgeJob => {
            json!([{"id": 40, "name": "ios-ci", "status": "completed", "conclusion": "success"}])
        }
    };
    Json(json!({ "total_count": runs.as_array().unwrap().len(), "workflow_runs": runs }))
}

async fn gh_jobs(
    axum::extract::Path((_, _, id)): axum::extract::Path<(String, String, u64)>,
) -> Json<Value> {
    let jobs = match id {
        // THE DISPLAY NAME, exactly as this repository's own CI reports it. The gate matches
        // jobs by display name, not by workflow key, and a fixture that said plain "bridge"
        // would have let the equality-test bug through.
        10 => json!([
            {"name": "ios-app", "conclusion": "success"},
            {"name": "bridge (build, test, clippy, guards, audit, coverage)",
             "conclusion": "success"},
        ]),
        // A run that succeeded overall without the job that builds this crate.
        40 => json!([{"name": "ios-app", "conclusion": "success"}]),
        _ => json!([]),
    };
    Json(json!({ "total_count": jobs.as_array().unwrap().len(), "jobs": jobs }))
}

async fn start_fake_github(script: GhScript) -> String {
    let app = Router::new()
        .route("/repos/:owner/:repo/actions/runs", get(gh_runs))
        .route("/repos/:owner/:repo/actions/runs/:id/jobs", get(gh_jobs))
        .with_state(script);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

// ---- The fake bridge, scripted per restart -----------------------------------------------

/// One scripted `/health` answer.
#[derive(Clone)]
struct Health {
    up: bool,
    version: String,
    stale: Vec<String>,
    /// `(server, command)` pairs the bridge reports as unresolvable on the child's PATH.
    unresolved: Vec<(String, String)>,
}

impl Health {
    fn up(version: &str) -> Health {
        Health {
            up: true,
            version: version.to_string(),
            stale: Vec::new(),
            unresolved: Vec::new(),
        }
    }
    fn down() -> Health {
        Health {
            up: false,
            version: String::new(),
            stale: Vec::new(),
            unresolved: Vec::new(),
        }
    }
    fn stale(version: &str, harness: &str) -> Health {
        Health {
            up: true,
            version: version.to_string(),
            stale: vec![harness.to_string()],
            unresolved: Vec::new(),
        }
    }
    /// Up, on the right version, and missing the binary for one of its MCP servers — the
    /// deployment that used to be reported as a complete success.
    fn missing_mcp_binary(version: &str, server: &str, command: &str) -> Health {
        Health {
            up: true,
            version: version.to_string(),
            stale: Vec::new(),
            unresolved: vec![(server.to_string(), command.to_string())],
        }
    }
}

#[derive(Clone)]
struct Scripted {
    /// The `launchctl` shim's record. Its count of [`changes`] is the restart generation, which is what
    /// makes "before the deploy", "after the deploy's kickstart" and "after the rollback's
    /// kickstart" three different answers without the test having to time anything.
    record: PathBuf,
    states: Arc<Vec<Health>>,
    schedule: Value,
}

async fn scripted_health(
    State(st): State<Scripted>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
    check_auth(&headers, BRIDGE_TOKEN)?;
    let generation = changes(&st.record).len();
    let answer = st.states[generation.min(st.states.len() - 1)].clone();
    if !answer.up {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false })),
        ));
    }
    let mut body = json!({ "ok": true, "version": answer.version });
    if !answer.unresolved.is_empty() {
        body["mcp_servers_unresolved"] = json!(answer
            .unresolved
            .iter()
            .map(|(server, command)| json!({
                "harness": "claude-code",
                "server": server,
                "command": command,
            }))
            .collect::<Vec<_>>());
    }
    if !answer.stale.is_empty() {
        body["containment_stale"] = json!(answer
            .stale
            .iter()
            .map(|h| json!({ "harness": h, "recorded": "1.0", "installed": "2.0" }))
            .collect::<Vec<_>>());
    }
    Ok((StatusCode::OK, Json(body)))
}

async fn scripted_schedule(
    State(st): State<Scripted>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    check_auth(&headers, BRIDGE_TOKEN)?;
    Ok(Json(st.schedule.clone()))
}

async fn start_scripted_bridge(st: Scripted) -> String {
    let app = Router::new()
        .route("/health", get(scripted_health))
        .route("/jesse/schedule", get(scripted_schedule))
        .with_state(st);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

// ---- The cargo shim ----------------------------------------------------------------------

/// A `cargo` that writes one release "binary" per `--bin` IT WAS ASKED FOR, each a script
/// printing `version`.
///
/// Deriving them from the argv rather than from a list of its own is what makes the manifest
/// test honest: a name that reaches `target/release` got there because the build phase asked
/// for it, so the assertion is about the deploy machinery and not about a second copy of the
/// list living in this file.
///
/// Plain POSIX shell — CI's `/bin/sh` is dash — and it runs with the working directory the
/// build phase sets, so `target/release` lands inside the clone's `bridge/` exactly where the
/// stage phase looks for it.
fn cargo_shim(path: &Path, record: &Path, version: &str, code: i32) -> PathBuf {
    let body = format!(
        "#!/bin/sh\n\
         printf '%s\\n' \"$*\" >> '{}'\n\
         mkdir -p target/release\n\
         want=0\n\
         for a in \"$@\"; do\n\
         \tif [ \"$want\" = 1 ]; then\n\
         \t\tprintf '#!/bin/sh\\necho {version}\\n' > \"target/release/$a\"\n\
         \t\tchmod 755 \"target/release/$a\"\n\
         \t\twant=0\n\
         \telif [ \"$a\" = --bin ]; then\n\
         \t\twant=1\n\
         \tfi\n\
         done\n\
         exit {code}\n",
        record.display(),
    );
    write_executable(path, body)
}

// ---- The world ---------------------------------------------------------------------------

struct World {
    clone: PathBuf,
    bin_dir: PathBuf,
    launchctl_record: PathBuf,
    /// Every argv the `cargo` shim was invoked with — the record of what the build phase
    /// actually asked to be built.
    cargo_record: PathBuf,
    head: String,
    side: String,
    gh: GhScript,
}

/// Everything wired together: a real repo, a fake GitHub, a fake bridge scripted with
/// `states`, and shims for `launchctl` and `cargo`.
async fn deploy_world(
    sc: &Scratch,
    states: Vec<Health>,
    schedule: Value,
    ci: Ci,
) -> (World, Arc<Sentinel>) {
    deploy_world_with_bins(sc, states, schedule, ci, embedded_deploy_bins()).await
}

/// The same world, with the deployed commit's `deploy-bins.toml` naming `bins`.
async fn deploy_world_with_bins(
    sc: &Scratch,
    states: Vec<Health>,
    schedule: Value,
    ci: Ci,
    bins: &[String],
) -> (World, Arc<Sentinel>) {
    deploy_world_with(sc, states, schedule, ci, bins, |_| {}).await
}

/// The same world, with `tweak` applied to the sentinel's config before it starts.
async fn deploy_world_with(
    sc: &Scratch,
    states: Vec<Health>,
    schedule: Value,
    ci: Ci,
    bins: &[String],
    tweak: impl FnOnce(&mut SentinelConfig),
) -> (World, Arc<Sentinel>) {
    let (clone, head, side) = make_repo(sc, bins);
    let launchctl_record = sc.path("launchctl.log");
    let launchctl = shim(&sc.path("launchctl"), &launchctl_record, 0, 0);
    let cargo_record = sc.path("cargo.log");
    let cargo = cargo_shim(&sc.path("cargo"), &cargo_record, NEW_VERSION, 0);

    let gh: GhScript = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    gh.lock().unwrap().insert(head.clone(), ci);
    let gh_url = start_fake_github(gh.clone()).await;

    let bridge_url = start_scripted_bridge(Scripted {
        record: launchctl_record.clone(),
        states: Arc::new(states),
        schedule,
    })
    .await;

    let mut cfg = config(sc, &bridge_url);
    cfg.deploy_clone = clone.clone();
    cfg.bin_dir = sc.path("bin");
    cfg.github_token = Some("read-only-test-token".to_string());
    cfg.github_api = gh_url;
    cfg.github_repo = "example/example".to_string();
    // Four seconds rather than ninety: the rollback tests deliberately let this window close,
    // twice, and the rule under test is "the version did not match", not "we waited".
    cfg.deploy_health_timeout = Duration::from_secs(4);
    cfg.bins.git = resolve_bin("git", &["/usr/bin/git"]);
    cfg.bins.launchctl = Some(launchctl);
    cfg.bins.cargo = Some(cargo);
    tweak(&mut cfg);
    let bin_dir = cfg.bin_dir.clone();
    std::fs::create_dir_all(&bin_dir).unwrap();
    let sen = Sentinel::new(cfg, None);
    (
        World {
            clone,
            bin_dir,
            launchctl_record,
            cargo_record,
            head,
            side,
            gh,
        },
        sen,
    )
}

/// Start a deploy through the ROUTER, so the bearer check, the rate limiter and the audit
/// line are all in the path — a deploy driven by calling the verb directly would skip the
/// gates that make it safe.
async fn post_deploy(sen: &Arc<Sentinel>, body: Value) -> (u16, Value) {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;
    let req = Request::builder()
        .method("POST")
        .uri("/sentinel/deploy")
        .header("authorization", format!("Bearer {SENTINEL_TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let resp = sentinel_app(sen.clone()).oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 22)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Wait for the spawned pipeline to reach a terminal state.
async fn await_deploy(sen: &Arc<Sentinel>) -> DeployRecord {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let snapshot = sen.state.lock().unwrap().deploy.clone();
        if let Some(rec) = snapshot {
            if rec.result.is_some() {
                return rec;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the deploy never finished: {:?}",
            sen.state.lock().unwrap().deploy
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Run the symlink at `<bin dir>/<name>` and return what it printed — the end-to-end proof
/// that the link resolves to the build this deploy staged.
fn run_link(bin_dir: &Path, name: &str) -> String {
    let out = std::process::Command::new(bin_dir.join(name))
        .output()
        .unwrap_or_else(|e| panic!("could not execute {}/{name}: {e}", bin_dir.display()));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn previous_map(sen: &Arc<Sentinel>) -> Previous {
    let text = std::fs::read_to_string(sen.cfg.previous_file()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Seed `<bin dir>` with a deployment that is already there, so a rollback has somewhere to
/// go back to. Returns the directory the links point into.
fn seed_installed(bin_dir: &Path, version: &str) -> PathBuf {
    let old = bin_dir.parent().unwrap().join("already-installed");
    std::fs::create_dir_all(&old).unwrap();
    for name in embedded_deploy_bins() {
        let p = old.join(name);
        write_executable(&p, format!("#!/bin/sh\necho {version}\n"));
        let link = bin_dir.join(name);
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&p, &link).unwrap();
    }
    old
}

// ---- The tests ---------------------------------------------------------------------------

/// THE ANCESTRY RULE, against a real unmerged commit.
///
/// This is the safety property the whole feature rests on: the sentinel can replace the bridge
/// binary, and what keeps that bounded is that the only thing it will build is a commit that
/// reached `main` — which, with branch protection, means a reviewed PR whose checks passed.
/// A commit that was merely pushed is refused, and the refusal happens BEFORE the CI call, so
/// an unmerged branch cannot even spend an API request.
#[tokio::test]
async fn an_unmerged_commit_is_refused_before_ci_is_consulted() {
    let sc = Scratch::new("deploy-ancestry");
    let (w, sen) = deploy_world(
        &sc,
        vec![Health::up(OLD_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    // The side commit is marked GREEN, so the only thing that can refuse it is ancestry.
    w.gh.lock().unwrap().insert(w.side.clone(), Ci::Green);

    let (status, body) = post_deploy(&sen, json!({ "ref": w.side })).await;
    assert_eq!(status, 202, "{body}");
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("failed"));
    assert_eq!(
        rec.phase, "resolve",
        "it must stop in resolve, not reach ci"
    );
    let reason = rec.reason.unwrap_or_default();
    assert!(reason.contains("not an ancestor"), "{reason}");
    // Nothing was built and nothing was restarted.
    assert!(!sen.cfg.build_store().exists());
    assert!(recorded(&w.launchctl_record).is_empty());
}

/// A ref that is neither `main` nor a full sha never reaches `git` at all.
#[tokio::test]
async fn a_ref_outside_the_alphabet_is_a_400() {
    let sc = Scratch::new("deploy-alphabet");
    let (_w, sen) = deploy_world(
        &sc,
        vec![Health::up(OLD_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    for bad in [
        "origin/main",
        "--upload-pack=/bin/sh",
        "main;id",
        "HEAD",
        "3dbea71",
    ] {
        let (status, body) = post_deploy(&sen, json!({ "ref": bad })).await;
        assert_eq!(status, 400, "{bad} was accepted: {body}");
    }
    // And no deploy was ever started, so the lock is free and state is untouched.
    assert!(sen.state.lock().unwrap().deploy.is_none());
    assert!(!sen.cfg.deploy_lock().exists());
}

/// RED, PENDING, ABSENT — and the fourth shape, a workflow that succeeded without running the
/// job that builds this crate. All four refuse, and each says which it was.
#[tokio::test]
async fn ci_that_is_not_green_refuses_and_names_the_kind() {
    for (ci, expect) in [
        (Ci::Red, "red"),
        (Ci::Pending, "pending"),
        (Ci::Absent, "none"),
        (Ci::SuccessWithoutBridgeJob, "red"),
    ] {
        let sc = Scratch::new("deploy-ci");
        let (w, sen) = deploy_world(
            &sc,
            vec![Health::up(OLD_VERSION)],
            json!({ "jobs": [] }),
            ci,
        )
        .await;
        let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
        assert_eq!(status, 202);
        let rec = await_deploy(&sen).await;
        assert_eq!(rec.result.as_deref(), Some("failed"), "{ci:?}");
        assert_eq!(rec.phase, "ci", "{ci:?} must stop in the ci phase");
        let reason = rec.reason.unwrap_or_default();
        assert!(reason.contains(expect), "{ci:?} → {reason}");
        // Resolve still happened, so the commit is known; the build never started.
        assert_eq!(rec.sha.as_deref(), Some(w.head.as_str()));
        assert!(!sen.cfg.build_store().exists(), "{ci:?} built something");
        // A commit with a green `bridge` job is still refused when the sha is not on main,
        // and one without it is refused even when its workflow passed — the two halves of
        // the gate are independent, and this is the half that catches a green-looking run.
        if ci == Ci::SuccessWithoutBridgeJob {
            let verdict = check_ci(&sen, &w.head).await.unwrap();
            assert_eq!(verdict.state, "red");
            assert!(verdict.detail.contains("bridge"), "{}", verdict.detail);
        }
    }
}

/// `force` is about the SCHEDULER, not about CI.
///
/// Two claims in one test, because they are the same claim from both sides: without `force` a
/// running chain is a `409` (a deploy kills the bridge, and a turn that dies mid-chain is lost
/// invisibly), and with `force` the deploy starts — and then still refuses, because CI is red.
/// There is no argument to this verb that installs a commit CI has not passed.
#[tokio::test]
async fn force_bypasses_a_running_chain_but_never_ci() {
    let sc = Scratch::new("deploy-force");
    let busy = json!({ "jobs": [
        { "id": "nightly", "running": true },
        { "id": "morning", "running": false },
    ]});
    let (_w, sen) = deploy_world(&sc, vec![Health::up(OLD_VERSION)], busy, Ci::Red).await;

    let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["running"], json!(["nightly"]));
    assert!(
        sen.state.lock().unwrap().deploy.is_none(),
        "nothing started"
    );

    let (status, _) = post_deploy(&sen, json!({ "ref": "main", "force": true })).await;
    assert_eq!(status, 202, "force must get past the running chain");
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("failed"));
    assert_eq!(rec.phase, "ci", "force must NOT get past CI");
}

/// THE HAPPY PATH, end to end.
///
/// The assertions that matter are the ones about the filesystem and about `running_sha`,
/// because those are what a later deploy and a later rollback are written in terms of. The
/// symlink is EXECUTED rather than merely read: a link whose target is right and whose
/// permissions are wrong is a bridge that will not start, and reading the link would not
/// notice.
#[tokio::test]
async fn a_healthy_deploy_repoints_the_symlinks_and_records_the_sha() {
    let sc = Scratch::new("deploy-ok");
    let (w, sen) = deploy_world(
        &sc,
        // Generation 0 is the old bridge; after the deploy's one kickstart it is the new one.
        vec![Health::up(OLD_VERSION), Health::up(NEW_VERSION)],
        json!({ "jobs": [{ "id": "nightly", "running": false }] }),
        Ci::Green,
    )
    .await;
    let previously_installed = seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202, "{body}");
    assert!(body["deploy_id"].is_string(), "{body}");

    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);
    assert_eq!(rec.phase, "finish");
    assert_eq!(rec.sha.as_deref(), Some(w.head.as_str()));
    assert!(rec.reason.unwrap_or_default().contains(NEW_VERSION));
    assert!(
        !rec.log_tail.is_empty(),
        "the phone needs something to show"
    );

    // All three links point into this commit's build directory, and all three run.
    let built = sen.cfg.build_store().join(&w.head);
    for name in embedded_deploy_bins() {
        assert_eq!(
            std::fs::read_link(w.bin_dir.join(name)).unwrap(),
            built.join(name),
            "{name}"
        );
        assert_eq!(run_link(&w.bin_dir, name), NEW_VERSION, "{name}");
    }
    // The rollback record names where they pointed BEFORE, which is the old install.
    let prev = previous_map(&sen);
    for name in embedded_deploy_bins() {
        assert_eq!(
            prev.get(name).map(String::as_str),
            Some(previously_installed.join(name).to_string_lossy().as_ref()),
            "{name}"
        );
    }
    // The bridge was kickstarted exactly once, and the commit is recorded as running.
    assert_eq!(changes(&w.launchctl_record).len(), 1);
    assert!(changes(&w.launchctl_record)[0].contains("kickstart -k"));
    assert_eq!(
        sen.state.lock().unwrap().running_sha.as_deref(),
        Some(w.head.as_str())
    );
    // The lock is released, so the next deploy is not blocked by this one.
    assert!(!sen.cfg.deploy_lock().exists());

    // The status card now answers with all three halves, and the deploy button's two
    // conditions (`origin_main.sha != running.sha`, `ci == green`) can be evaluated from it.
    let card = jesse_bridge::sentinel::deploy_status_document(&sen).await;
    assert_eq!(card["running"]["sha"], json!(w.head));
    assert_eq!(card["running"]["version"], json!(NEW_VERSION));
    assert_eq!(card["origin_main"]["sha"], json!(w.head));
    assert_eq!(card["origin_main"]["ci"], json!("green"));
    assert_eq!(card["origin_main"]["version"], json!(NEW_VERSION));
    assert_eq!(card["deploy"]["result"], json!("ok"));

    // And the same commit is refused a second time without `force` — it is already running.
    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let again = await_deploy(&sen).await;
    assert_eq!(again.result.as_deref(), Some("failed"));
    assert!(
        again
            .reason
            .unwrap_or_default()
            .contains("already the running bridge"),
        "a redeploy of the running commit must be refused without force"
    );
}

/// A deploy onto a bridge that is not loaded loads it, instead of failing a kickstart and
/// rolling back to binaries that a kickstart cannot start either.
#[tokio::test]
async fn a_deploy_loads_an_unloaded_bridge() {
    let sc = Scratch::new("deploy-load");
    let ld = FakeLaunchd::new(&sc, false);
    let ours = ld.config(&sc, NO_BRIDGE);
    let (w, sen) = deploy_world_with(
        &sc,
        vec![Health::up(NEW_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
        embedded_deploy_bins(),
        |cfg| {
            cfg.bins.launchctl = ours.bins.launchctl;
            cfg.bridge_plist = ours.bridge_plist;
            cfg.load_timing = ours.load_timing;
        },
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202, "{body}");
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);
    assert!(ld.loaded());
    assert_eq!(ld.count("bootstrap"), 1);
    assert_eq!(ld.count("kickstart"), 0);
}

/// The deploy's restart waits for a verb in flight. Its own permit went back with the `202`, so
/// without this it could bootstrap the bridge in the middle of a `reload-env`.
#[tokio::test]
async fn a_deploy_restart_waits_for_a_verb_in_flight() {
    let sc = Scratch::new("deploy-singleflight");
    let (w, sen) = deploy_world(
        &sc,
        vec![Health::up(OLD_VERSION), Health::up(NEW_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202, "{body}");
    let held = sen.verb_lock.lock().await;
    wait_for("the restart phase", || {
        let st = sen.state.lock().unwrap();
        st.deploy.as_ref().is_some_and(|d| d.phase == "restart")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Not even a look: what it would see is a label halfway through somebody else's change.
    assert!(
        recorded(&w.launchctl_record).is_empty(),
        "{:?}",
        recorded(&w.launchctl_record)
    );
    drop(held);
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);
    assert_eq!(changes(&w.launchctl_record).len(), 1);
}

/// A `codesign` that records its argv and exits `sign_code` when asked to sign (`-f`) and
/// `verify_code` when asked to verify (`-v`), so each half of the signing step can fail alone.
fn codesign_shim(path: &Path, record: &Path, sign_code: i32, verify_code: i32) -> PathBuf {
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = -v ]; then exit {verify_code}; fi\nexit {sign_code}\n",
        record.display()
    );
    write_executable(path, body)
}

/// A world whose sentinel signs with `TEST-IDENTITY` through a `codesign` shim.
async fn signing_world(
    sc: &Scratch,
    states: Vec<Health>,
    sign_code: i32,
    verify_code: i32,
) -> (World, Arc<Sentinel>, PathBuf) {
    let record = sc.path("codesign.log");
    let codesign = codesign_shim(&sc.path("codesign"), &record, sign_code, verify_code);
    let (w, sen) = deploy_world_with(
        sc,
        states,
        json!({ "jobs": [] }),
        Ci::Green,
        embedded_deploy_bins(),
        |cfg| {
            cfg.bins.codesign = Some(codesign);
            cfg.codesign_identity = Some("TEST-IDENTITY".to_string());
        },
    )
    .await;
    (w, sen, record)
}

/// THE PRIVACY-GRANT DEFECT: ad hoc signing gave every deploy a new code identity, so macOS
/// treated each build as a new app and its Local Network grant did not carry over.
///
/// With an identity configured every staged binary is signed with it under a fixed
/// identifier (the bridge's own launchd label) and then verified, before the swap.
#[tokio::test]
async fn a_configured_identity_signs_and_verifies_every_binary_before_the_swap() {
    let sc = Scratch::new("deploy-sign-ok");
    let (w, sen, record) = signing_world(
        &sc,
        vec![Health::up(OLD_VERSION), Health::up(NEW_VERSION)],
        0,
        0,
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202, "{body}");
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);

    let calls = recorded(&record);
    let built = sen.cfg.build_store().join(&w.head);
    let label = sen.cfg.label(ServiceSlot::Bridge).to_string();
    for name in embedded_deploy_bins() {
        let p = built.join(name);
        let ident = signing_identifier(&label, name);
        assert!(
            calls.contains(&format!("-f -s TEST-IDENTITY -i {ident} {}", p.display())),
            "{name} was not signed as {ident}: {calls:?}"
        );
        assert!(
            calls.contains(&format!("-v {}", p.display())),
            "{name} was not verified: {calls:?}"
        );
    }
    assert_eq!(signing_identifier(&label, "jesse-bridge"), label);
}

/// A signing failure fails the deploy in the stage phase BEFORE a single symlink moves or the
/// bridge is restarted: the old binary goes on running.
#[tokio::test]
async fn a_signing_failure_aborts_the_deploy_before_the_swap() {
    for (tag, sign_code, verify_code, want) in [
        ("sign", 1, 0, "codesign failed"),
        ("verify", 0, 1, "codesign -v rejected"),
    ] {
        let sc = Scratch::new(&format!("deploy-sign-fail-{tag}"));
        let (w, sen, _) =
            signing_world(&sc, vec![Health::up(OLD_VERSION)], sign_code, verify_code).await;
        let previously_installed = seed_installed(&w.bin_dir, OLD_VERSION);

        let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
        assert_eq!(status, 202, "{body}");
        let rec = await_deploy(&sen).await;
        assert_eq!(
            rec.result.as_deref(),
            Some("failed"),
            "{tag}: {:?}",
            rec.reason
        );
        assert_eq!(rec.phase, "stage", "{tag}");
        assert!(
            rec.reason.clone().unwrap_or_default().contains(want),
            "{tag}: {:?}",
            rec.reason
        );

        for name in embedded_deploy_bins() {
            assert_eq!(
                std::fs::read_link(w.bin_dir.join(name)).unwrap(),
                previously_installed.join(name),
                "{tag}: {name} moved"
            );
            assert_eq!(run_link(&w.bin_dir, name), OLD_VERSION, "{tag}: {name}");
        }
        assert!(
            recorded(&w.launchctl_record).is_empty(),
            "{tag}: the bridge was restarted"
        );
        assert!(
            !sen.cfg.previous_file().exists(),
            "{tag}: a rollback record was written"
        );
        assert!(sen.state.lock().unwrap().running_sha.is_none(), "{tag}");
    }
}

/// THE BOOTSTRAPPING DEFECT, at the layer it lives in: the binary set comes from the TREE
/// BEING DEPLOYED, so a commit that introduces a binary installs it on its own first run.
///
/// The name here is one this build has never heard of — it is not in `deploy-bins.toml`, not
/// a `cargo` target, not in any list in this file. It reaches the build phase's argv, the
/// staging directory and `~/.local/bin` for exactly one reason: the deployed commit says the
/// deployment is made of it. That is the whole fix, and it is why nothing else in this test
/// had to be edited to add a binary.
///
/// While the list was a `const` this was impossible by construction: a deploy is run by the
/// already-running sentinel, which is not one of the binaries a deploy replaces, so its list
/// was as old as the last hand install. `jesse-places-mcp` joined the set in 0.100.0 and was
/// never staged by any deploy after it.
#[tokio::test]
async fn a_binary_the_commit_adds_is_built_staged_and_linked() {
    let sc = Scratch::new("deploy-manifest");
    let mut bins = embedded_deploy_bins().to_vec();
    bins.push("jesse-newcomer-mcp".to_string());
    let (w, sen) = deploy_world_with_bins(
        &sc,
        vec![Health::up(OLD_VERSION), Health::up(NEW_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
        &bins,
    )
    .await;
    // The already-installed deployment does NOT have it — this is the first run that could.
    let previously_installed = seed_installed(&w.bin_dir, OLD_VERSION);
    assert!(!previously_installed.join("jesse-newcomer-mcp").exists());

    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);

    // The BUILD asked for it. One list feeds both `--bin` and the staging loop, so this and
    // the symlink below cannot disagree.
    let asked = std::fs::read_to_string(&w.cargo_record).unwrap();
    assert!(
        asked.contains("--bin jesse-newcomer-mcp"),
        "the build phase did not ask for the binary the commit declares: {asked}"
    );
    // …and it is staged, linked, and runnable.
    let built = sen.cfg.build_store().join(&w.head);
    assert_eq!(
        std::fs::read_link(w.bin_dir.join("jesse-newcomer-mcp")).unwrap(),
        built.join("jesse-newcomer-mcp")
    );
    assert_eq!(run_link(&w.bin_dir, "jesse-newcomer-mcp"), NEW_VERSION);
    // A name with no previous install is recorded as ABSENT, which is what would make a
    // rollback remove it rather than leave a binary the operator never had.
    assert_eq!(previous_map(&sen).get("jesse-newcomer-mcp"), None);
}

/// THE 0.182.0 ROLLBACK, at the layer it lives in: a launcher the deployed commit lists is
/// staged from the commit's `bridge/launchers/`, linked into `~/.local/bin`, and runnable —
/// with no hand-run install step — and a rollback takes it back to what was there before,
/// including a copy an operator had installed by hand.
#[tokio::test]
async fn a_launcher_the_commit_lists_is_staged_linked_and_rolled_back() {
    let launcher = embedded_deploy_manifest()
        .launchers
        .first()
        .expect("the committed manifest lists a launcher")
        .clone();

    // A deploy that succeeds: the launcher is linked into this commit's build directory.
    let sc = Scratch::new("deploy-launcher-ok");
    let (w, sen) = deploy_world(
        &sc,
        vec![Health::up(OLD_VERSION), Health::up(NEW_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);
    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);
    let built = sen.cfg.build_store().join(&w.head);
    assert_eq!(
        std::fs::read_link(w.bin_dir.join(&launcher)).unwrap(),
        built.join(&launcher)
    );
    assert_eq!(
        run_link(&w.bin_dir, &launcher),
        format!("launcher {NEW_VERSION}")
    );
    // It is not handed to cargo: a script is not a `--bin`.
    let asked = std::fs::read_to_string(&w.cargo_record).unwrap();
    assert!(!asked.contains(&format!("--bin {launcher}")), "{asked}");
    assert_eq!(
        previous_map(&sen).get(&launcher),
        None,
        "it was absent before"
    );

    // A deploy that rolls back, over a launcher installed BY HAND as a real file: the file's
    // content comes back, and the failed build's link does not stay.
    let sc = Scratch::new("deploy-launcher-rollback");
    let (w, sen) = deploy_world(
        &sc,
        vec![
            Health::up(OLD_VERSION),
            Health::missing_mcp_binary(NEW_VERSION, "google", "workspace-mcp"),
        ],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);
    write_executable(&w.bin_dir.join(&launcher), "#!/bin/sh\necho by hand\n");
    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(
        rec.result.as_deref(),
        Some("rolled_back"),
        "{:?}",
        rec.reason
    );
    // The host program's branch of the message, not "add it to deploy-bins.toml".
    let reason = rec.reason.unwrap_or_default();
    assert!(
        reason.contains("install `workspace-mcp` on the host"),
        "{reason}"
    );
    assert_eq!(run_link(&w.bin_dir, &launcher), "by hand");
}

/// THE SILENT FAILURE, at the layer it lives in: a deployment whose child MCP config names a
/// server with no resolvable binary is NOT a successful deployment.
///
/// The bridge comes back up, on the right version, with a green `/health` — and it reports
/// that one of its MCP servers has no binary the child can execute. That is a capability the
/// deployment lost, invisibly, on every turn; before this it was reported as `ok`. It fails
/// IMMEDIATELY rather than waiting out the health window, because no amount of waiting
/// installs a binary.
#[tokio::test]
async fn a_deployment_missing_an_mcp_binary_rolls_back_instead_of_reporting_success() {
    let sc = Scratch::new("deploy-mcp-missing");
    let (w, sen) = deploy_world(
        &sc,
        vec![
            Health::up(OLD_VERSION),
            Health::missing_mcp_binary(NEW_VERSION, "places", "jesse-places-mcp"),
        ],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    let previously_installed = seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(
        rec.result.as_deref(),
        Some("rolled_back"),
        "{:?}",
        rec.reason
    );
    let reason = rec.reason.unwrap_or_default();
    assert!(
        reason.contains("places") && reason.contains("jesse-places-mcp"),
        "the rollback must name the server and the command that did not resolve: {reason}"
    );

    // Every link is back on the old install, and the commit is not recorded as running.
    for name in embedded_deploy_bins() {
        assert_eq!(
            std::fs::read_link(w.bin_dir.join(name)).unwrap(),
            previously_installed.join(name),
            "{name} was left on the failed build"
        );
    }
    assert_eq!(sen.state.lock().unwrap().running_sha, None);
}

/// THE ROLLBACK. The bridge comes back on the OLD version — the symptom of a swap that
/// silently did nothing, and the reason the deploy checks a version rather than a heartbeat.
#[tokio::test]
async fn a_version_mismatch_rolls_back_to_the_previous_symlinks() {
    let sc = Scratch::new("deploy-rollback");
    let (w, sen) = deploy_world(
        &sc,
        // It never becomes the new version, however many times it is restarted.
        vec![Health::up(OLD_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    let previously_installed = seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(
        rec.result.as_deref(),
        Some("rolled_back"),
        "{:?}",
        rec.reason
    );
    assert_eq!(rec.phase, "rollback");
    let reason = rec.reason.unwrap_or_default();
    assert!(
        reason.contains("0.93.0") && reason.contains("0.94.0"),
        "{reason}"
    );

    // The links are back on the old install and still executable.
    for name in embedded_deploy_bins() {
        assert_eq!(
            std::fs::read_link(w.bin_dir.join(name)).unwrap(),
            previously_installed.join(name),
            "{name} was left on the failed build"
        );
        assert_eq!(run_link(&w.bin_dir, name), OLD_VERSION, "{name}");
    }
    // Two kickstarts: the deploy's and the rollback's.
    assert_eq!(changes(&w.launchctl_record).len(), 2);
    // A rolled-back deploy did NOT change what is running, so `running_sha` stays as it was —
    // which, before any successful deploy, is nothing. Claiming the sha here would make the
    // next deploy of that commit refuse itself as "already running".
    assert_eq!(sen.state.lock().unwrap().running_sha, None);
    // The build is still on disk: it is the evidence, and pruning it would delete the thing
    // someone now has to look at.
    assert!(sen.cfg.build_store().join(&w.head).is_dir());
}

/// A NEW stale containment record fails the deploy the same way a wrong version does — and it
/// fails it IMMEDIATELY, because no amount of waiting makes a record match the host.
#[tokio::test]
async fn a_newly_stale_containment_record_rolls_back() {
    let sc = Scratch::new("deploy-stale");
    let (w, sen) = deploy_world(
        &sc,
        vec![
            // Before: healthy, and `claude-code` is ALREADY stale.
            Health::stale(OLD_VERSION, "claude-code"),
            // After: the right version, but now `codex` is stale too.
            Health::stale(NEW_VERSION, "codex"),
        ],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(
        rec.result.as_deref(),
        Some("rolled_back"),
        "{:?}",
        rec.reason
    );
    let reason = rec.reason.unwrap_or_default();
    assert!(
        reason.contains("containment") && reason.contains("codex"),
        "{reason}"
    );
    // `claude-code` was stale before, so it is not what failed the deploy.
    assert!(!reason.contains("claude-code"), "{reason}");
}

/// THE WORST CASE: the deploy failed AND the old binaries did not come back either. It gets its
/// own result, because it is the one outcome where nobody should be told the system is fine.
#[tokio::test]
async fn a_rollback_that_does_not_come_up_reports_rolled_back_unhealthy() {
    let sc = Scratch::new("deploy-unhealthy");
    let (w, sen) = deploy_world(
        &sc,
        vec![
            Health::up(OLD_VERSION), // before the deploy
            Health::up(OLD_VERSION), // after the deploy's kickstart: wrong version
            Health::down(),          // after the rollback's kickstart: nothing answers
        ],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);

    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(
        rec.result.as_deref(),
        Some("rolled_back_unhealthy"),
        "{:?}",
        rec.reason
    );
    let reason = rec.reason.unwrap_or_default();
    assert!(reason.contains("hands on the host"), "{reason}");
    // The links were still put back, even though what they point at is not answering: the
    // rollback's job is to restore the previous deployment, and whether that deployment then
    // starts is a separate fact the result already carries.
    for name in embedded_deploy_bins() {
        assert_eq!(run_link(&w.bin_dir, name), OLD_VERSION, "{name}");
    }
    assert_eq!(changes(&w.launchctl_record).len(), 2);
}

/// A lock naming a DEAD pid is reclaimed; one naming a live process is not.
///
/// The dead case is the one that matters in practice — a sentinel killed mid-build leaves
/// exactly that behind, and without reclamation every later deploy would refuse until someone
/// reached the host, which is the situation this whole service exists to avoid.
#[tokio::test]
async fn a_stale_lock_from_a_dead_pid_is_reclaimed_and_a_live_one_is_not() {
    let sc = Scratch::new("deploy-lock");
    let (w, sen) = deploy_world(
        &sc,
        vec![Health::up(OLD_VERSION), Health::up(NEW_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    std::fs::create_dir_all(sen.cfg.deploy_lock().parent().unwrap()).unwrap();

    // pid 1 is alive and is not us. It cannot be signalled by this user either, and EPERM has
    // to read as "alive" — reclaiming on the strength of "I am not allowed to look" would let
    // two deploys run at once.
    std::fs::write(sen.cfg.deploy_lock(), "1\n").unwrap();
    let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 409, "{body}");
    assert!(body["error"].as_str().unwrap().contains("pid 1"), "{body}");

    // A pid that has exited and been reaped.
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let dead = child.id();
    child.wait().unwrap();
    std::fs::write(sen.cfg.deploy_lock(), format!("{dead}\n")).unwrap();

    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202, "a lock held by a dead pid must be reclaimed");
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);
    assert_eq!(
        sen.state.lock().unwrap().running_sha.as_deref(),
        Some(w.head.as_str())
    );
    assert!(!sen.cfg.deploy_lock().exists(), "the lock is released");
}

/// A second deploy while one is running is refused — the single-flight permit is gone by then
/// (the verb answered `202` twenty minutes earlier), so this is the deploy lock's own job.
#[tokio::test]
async fn a_second_deploy_while_one_runs_is_refused() {
    let sc = Scratch::new("deploy-concurrent");
    let (_w, sen) = deploy_world(
        &sc,
        // Never becomes the new version, so the first deploy sits in its health window long
        // enough for the second request to arrive.
        vec![Health::up(OLD_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);

    // Wait until the pipeline is past `resolve` so it is unambiguously in flight.
    let deadline = Instant::now() + Duration::from_secs(30);
    while sen
        .state
        .lock()
        .unwrap()
        .deploy
        .as_ref()
        .map(|d| d.phase.clone())
        == Some("resolve".to_string())
    {
        assert!(Instant::now() < deadline, "the deploy never left resolve");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, body) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("already running"),
        "{body}"
    );
    let _ = await_deploy(&sen).await;
}

/// The build store is pruned to three, and a deploy that succeeds is what triggers it.
#[tokio::test]
async fn a_successful_deploy_prunes_the_store_to_three_builds() {
    let sc = Scratch::new("deploy-prune");
    let (w, sen) = deploy_world(
        &sc,
        vec![Health::up(OLD_VERSION), Health::up(NEW_VERSION)],
        json!({ "jobs": [] }),
        Ci::Green,
    )
    .await;
    seed_installed(&w.bin_dir, OLD_VERSION);
    // Four older builds already in the store, none of them in use.
    let store = sen.cfg.build_store();
    for i in 0..4 {
        let sha = format!("{i}").repeat(40)[..40].to_string();
        std::fs::create_dir_all(store.join(&sha)).unwrap();
        std::fs::write(store.join(&sha).join("jesse-bridge"), b"old").unwrap();
    }

    let (status, _) = post_deploy(&sen, json!({ "ref": "main" })).await;
    assert_eq!(status, 202);
    let rec = await_deploy(&sen).await;
    assert_eq!(rec.result.as_deref(), Some("ok"), "{:?}", rec.reason);

    let left: Vec<String> = std::fs::read_dir(&store)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| is_full_sha(n))
        .collect();
    assert_eq!(left.len(), KEEP_BUILDS, "kept {left:?}");
    assert!(
        left.contains(&w.head),
        "the build just deployed must survive"
    );
    // The pure function backing this is exercised in the unit tests; what this asserts is
    // that the finish phase actually calls it, with the live links protected.
    assert!(prune_builds(
        &w.bin_dir,
        &store,
        &previous_map(&sen),
        KEEP_BUILDS,
        embedded_deploy_bins()
    )
    .is_empty());
    assert!(w.clone.join(".git").is_dir());
}
