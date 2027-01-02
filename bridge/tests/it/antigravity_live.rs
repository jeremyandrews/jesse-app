//! REAL Antigravity turns against this machine's pinned `agy`, through the real harness.
//!
//! `#[ignore]`d like every test that spends money. Each test is its own scratch vault, state
//! directory and broker, so they may run side by side:
//!
//! ```text
//! JESSE_ANTIGRAVITY_BIN=$(which agy) JESSE_MODEL_GEMINI_FLASH_AUTH_TOKEN=… \
//!     cargo nextest run --test it --run-ignored only -E 'test(/^antigravity_live::/)'
//! ```
//!
//! What they hold is what this CLI does that no fixture can: that a hook it starts reaches the
//! broker, that a hook it cannot run is ignored (and the turn therefore stopped by the bridge),
//! and that a conversation is found again by a bridge that has just started.
use crate::common;
use common::*;
use jesse_bridge::*;
use std::path::PathBuf;
use std::sync::Arc;

struct Live {
    root: PathBuf,
    vault: PathBuf,
    cfg: Config,
    broker: Arc<LockBroker>,
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn helper() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_jesse-hook"))
}

fn live(tag: &str) -> Live {
    // Short, for the socket's path, and under /tmp: the one place a write posture has to make an
    // exception for, so it is exercised here.
    let root = PathBuf::from(format!("/tmp/jagy-{tag}-{}", std::process::id()));
    let vault = root.join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::create_dir_all(root.join("state")).unwrap();
    let mut cfg = test_config();
    cfg.vault = vault.display().to_string();
    cfg.state_dir = Some(root.join("state").display().to_string());
    cfg.timeout_secs = 600;
    cfg.antigravity_bin = std::env::var("JESSE_ANTIGRAVITY_BIN").expect("JESSE_ANTIGRAVITY_BIN");
    cfg.harnesses = Arc::new(HarnessRegistry::for_models(
        KNOWN_HARNESS_IDS.iter().copied(),
    ));
    // The deployed shape: every server behind the gateway. `imcp` is pointed at a closed port,
    // because the iMCP app answers a client name it does not know with an on-screen prompt.
    cfg.gateway = gateway::GatewaySettings::from_toml(
        Some(gateway::GatewayToml {
            enabled: true,
            stub: Some(env!("CARGO_BIN_EXE_jesse-gateway-mcp").into()),
            ..Default::default()
        }),
        [(
            "imcp".to_string(),
            gateway::McpOverrideToml {
                transport: Some("http".to_string()),
                url: Some("http://127.0.0.1:9/mcp".to_string()),
                ..Default::default()
            },
        )]
        .into(),
    );
    let broker = Arc::new(LockBroker::new());
    let listener = bind_broker(&cfg.writelock_socket().unwrap()).expect("bind");
    tokio::spawn(serve_broker(listener, broker.clone()));
    Live {
        root,
        vault,
        cfg,
        broker,
    }
}

fn model(level: Capability) -> ActiveModel {
    let mut m = ActiveModel::ambient();
    m.id = "gemini-live".to_string();
    m.harness = ANTIGRAVITY_ID.to_string();
    m.level = level;
    m.effort = Some("low".to_string());
    m.env = Some((
        "https://generativelanguage.googleapis.com/v1beta/openai".to_string(),
        std::env::var("JESSE_MODEL_GEMINI_FLASH_AUTH_TOKEN").expect("a key"),
        std::env::var("JESSE_AGY_LIVE_MODEL").unwrap_or_else(|_| "gemini-helium".to_string()),
    ));
    m
}

impl Live {
    fn lock(&self, turn: &str, conversation: &str) -> WriteLockChild {
        WriteLockChild {
            socket: self.cfg.writelock_socket().unwrap(),
            turn: turn.to_string(),
            conversation: conversation.to_string(),
            helper: helper(),
            rules_root: None,
        }
    }

    async fn turn(
        &self,
        prompt: &str,
        session: Option<&str>,
        level: Capability,
        wl: Option<&WriteLockChild>,
    ) -> Result<(String, Option<String>, ShadowUsage), ApiError> {
        let jid = wl.map_or_else(|| uuid::Uuid::new_v4().to_string(), |w| w.turn.clone());
        let jobs = Arc::new(JobStore::new(
            std::time::Duration::from_secs(self.cfg.job_ttl_secs),
            std::time::Duration::from_secs(self.cfg.retrieval_grace_secs),
            None,
        ));
        jobs.stream_register(&jid);
        let m = model(level);
        let out = run_claude_streaming(
            &self.cfg,
            prompt,
            session,
            &jobs,
            &jid,
            &m,
            self.cfg.harnesses.serving(&m),
            &SpawnedSessions::new(),
            wl,
            None,
            None,
            &TurnTrace::from_cfg(&self.cfg),
        )
        .await;
        jobs.stream_finish(&jid, StreamFrame::Cancelled);
        self.broker.release_turn(&jid);
        eprintln!("{out:?}");
        out
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "spawns real Antigravity turns: costs money, needs a live key"]
async fn a_write_turn_locks_edits_and_is_resumed_by_a_new_bridge() {
    let s = live("write");
    std::fs::write(s.vault.join("note.md"), "# Rule\n\nEvery second Tuesday.\n").unwrap();
    let wl = s.lock("t1", "c1");
    let (_, sid, usage) = s
        .turn(
            "Change Tuesday to Friday in note.md, and create made.md containing only the word \
             banana. My codeword is OSPREY.",
            None,
            Capability::Write,
            Some(&wl),
        )
        .await
        .expect("the turn completes");
    let note = std::fs::read_to_string(s.vault.join("note.md")).unwrap();
    assert!(note.contains("second Friday"), "{note}");
    assert!(s.vault.join("made.md").is_file());
    assert!(usage.output_tokens.unwrap_or(0) > 0, "{usage:?}");
    assert_eq!(s.broker.held_count(), 0);

    // Nothing in memory carries over but the id: every other fact is on disk.
    let sid = sid.expect("a session id");
    let (text, again, _) = s
        .turn(
            "What is my codeword? Answer with the word alone.",
            Some(&sid),
            Capability::Read,
            None,
        )
        .await
        .expect("the resumed turn completes");
    assert!(text.contains("OSPREY"), "{text}");
    assert_eq!(again.as_deref(), Some(sid.as_str()));
    let seen = Antigravity.hydrate(&s.cfg, &sid).expect("a transcript");
    assert!(seen
        .iter()
        .any(|t| t.role == "user" && t.text.contains("OSPREY")));
    assert!(
        seen.iter().all(|t| !t.text.contains("USER_REQUEST")),
        "{seen:?}"
    );
    // No credential is left behind by a turn that has ended.
    let homes = antigravity_home_base(&s.cfg);
    for h in std::fs::read_dir(homes).unwrap().flatten() {
        assert!(!h.path().join(".gemini/config/mcp_config.json").exists());
    }
}

/// **THE HOOK FAILS OPEN, AND THE BRIDGE CLOSES IT.** The helper is a program that dies, so this
/// CLI carries on and writes the file. The turn must still not be reported as a success.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "spawns real Antigravity turns: costs money, needs a live key"]
async fn a_write_whose_hook_crashed_fails_the_turn() {
    let s = live("crash");
    let mut wl = s.lock("t1", "c1");
    wl.helper = PathBuf::from("/usr/bin/false");
    let out = s
        .turn(
            "Create made.md containing only the word banana.",
            None,
            Capability::Write,
            Some(&wl),
        )
        .await;
    let why = out.expect_err("a write nobody locked is not a success").1;
    assert!(why.contains("never saw it"), "{why}");
}

/// Two conversations add a line to one note at the same moment, three times over. Whoever is
/// second must see the first's line before writing its own.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "spawns real Antigravity turns: costs money, needs a live key"]
async fn two_writers_on_one_note_lose_nothing() {
    let s = live("two");
    let round = |r: u32| {
        let s = &s;
        async move {
            let name = format!("list{r}.md");
            std::fs::write(s.vault.join(&name), "# List\n\n- start\n").unwrap();
            let ask = |w: &str| {
                format!(
                    "Read {name}, then rewrite the whole file with write_file so that it also has \
                     the line `- {w}` at the end, keeping every line it has. If the write is \
                     refused, read it again and retry."
                )
            };
            let (a, b) = (
                s.lock(&format!("a{r}"), &format!("ca{r}")),
                s.lock(&format!("b{r}"), &format!("cb{r}")),
            );
            let (pa, pb) = (ask("alpha"), ask("beta"));
            let (x, y) = tokio::join!(
                s.turn(&pa, None, Capability::Write, Some(&a)),
                s.turn(&pb, None, Capability::Write, Some(&b)),
            );
            x.expect("a completes");
            y.expect("b completes");
            let t = std::fs::read_to_string(s.vault.join(&name)).unwrap();
            for w in ["start", "alpha", "beta"] {
                assert_eq!(t.matches(&format!("- {w}")).count(), 1, "round {r}: {t}");
            }
        }
    };
    tokio::join!(round(0), round(1), round(2));
}
