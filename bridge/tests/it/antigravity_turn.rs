//! What the bridge makes of an Antigravity child that misbehaves, with a stand-in for the CLI.
//!
//! Real: `Antigravity::command` builds the child and its home, the shipping driver reads it,
//! `run_claude_streaming` runs the turn, and a hook the child starts is the real `jesse-hook`
//! asking a real broker. Not real: the child, a `/bin/sh` script that writes the event stream as
//! it was captured from agy 1.6.7. It cannot show that the CLI behaves so; `antigravity_live.rs`
//! and the containment battery ask the CLI itself.
//!
//! Nothing here waits on a clock. A child that has to pause waits for a file.
use crate::common;
use common::*;
use jesse_bridge::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The key a turn is configured with. It must reach no file and no process.
const KEY: &str = "AIza-not-a-real-key-0123456789";

/// POSIX `sh`: CI's `/bin/sh` is dash. `@MODE@` and `@DIR@` are put in before it is written, so
/// tests that run side by side share nothing.
const FAKE_AGY: &str = r#"#!/bin/sh
mode="@MODE@"; dir="@DIR@"
env > "$dir/env"; printf '%s\n' "$@" > "$dir/args"; echo $$ > "$dir/pid"; pwd > "$dir/cwd"
cp -R "$HOME" "$dir/home"
sid="11111111-2222-3333-4444-555555555555"
while [ $# -gt 0 ]; do [ "$1" = "--conversation" ] && sid="$2"; shift; done
say()  { printf '%s\n' "$1"; }
step() { say "{\"event\":\"step_update\",\"step_update\":{\"conversation_id\":\"$sid\",$1}}"; }
text() { step "\"step_index\":1,\"state\":\"ACTIVE\",\"step_type\":\"agent_response\",\"text_delta\":\"$1\""; }
used() { step "\"step_index\":1,\"state\":\"DONE\",\"step_type\":\"agent_response\",\"text_delta\":\"\",\"usage\":{\"input_tokens\":$1,\"output_tokens\":$2,\"thinking_tokens\":$3,\"cache_read_tokens\":$4,\"total_tokens\":9}"; }
wrote() { step "\"step_index\":7,\"state\":\"DONE\",\"step_type\":\"tool\",\"tool_name\":\"write_file\",\"tool_info\":{\"parameters\":{}}"; }
# As the CLI does it: whatever the hook prints or exits with, only a `deny` stops the call.
hook() {
  cmd=$(tr '{' '\n' < "$HOME/.gemini/config/hooks.json" | sed -n "s/.*\"command\":\"\\([^\"]*--event pre[^\"]*\\)\".*/\\1/p")
  printf '%s' "{\"conversationId\":\"$sid\",\"cwd\":\"$PWD\",\"stepIdx\":7,\"toolCall\":{\"name\":\"write_file\",\"args\":{\"Path\":\"$PWD/made.md\",\"Content\":\"x\"}}}" | sh -c "$cmd" > "$dir/hook" 2>&1
}
done_with() { say "{\"event\":\"result\",\"result\":{\"conversation_id\":\"$sid\",\"status\":\"SUCCESS\",\"response\":\"$1\",\"usage\":{\"input_tokens\":999999,\"output_tokens\":999999}}}"; }
say "{\"event\":\"init\",\"conversation_id\":\"$sid\"}"
IFS= read -r prompt; printf '%s\n' "$prompt" > "$dir/prompt"
case "$mode" in
  plain)
    text "FIRST"
    while [ ! -e "$dir/go" ]; do sleep 0.02; done
    text " SECOND"; used 100 40 30 5; used 200 60 10 7
    done_with "FIRST SECOND" ;;
  silent)   text "I will look."; done_with "" ;;
  cut)      text "FIRST"; exit 0 ;;
  unhooked) wrote; done_with "Written." ;;
  hooked)   hook; wrote; done_with "Written." ;;
  stuck)    sleep 300 & echo $! > "$dir/child"; text "FIRST"; wait ;;
  badkey)   say "{\"event\":\"result\",\"result\":{\"status\":\"ERROR\",\"error\":\"API_KEY_INVALID: API key not valid\"}}"; exit 3 ;;
  limit)    say "{\"event\":\"result\",\"result\":{\"status\":\"ERROR\",\"error\":\"Error 429, RESOURCE_EXHAUSTED\"}}"; exit 3 ;;
esac
# A conversation is on disk once the child has been told that no more is coming.
while IFS= read -r _; do :; done
mkdir -p "$HOME/.gemini/antigravity-cli/conversations"
: > "$HOME/.gemini/antigravity-cli/conversations/$sid.db"
"#;

struct Rig {
    root: PathBuf,
    cfg: Config,
    broker: Arc<LockBroker>,
    jobs: Arc<JobStore>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.cfg.antigravity_bin);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Rig {
    fn new(mode: &str) -> Rig {
        // Short, for the broker's socket, and under /tmp for the same reason.
        let root = PathBuf::from(format!("/tmp/jagt-{mode}-{}", random_hex()));
        for d in ["state", "vault", "seen"] {
            std::fs::create_dir_all(root.join(d)).expect("a scratch directory");
        }
        let root = root.canonicalize().expect("it exists");
        let script = FAKE_AGY
            .replace("@MODE@", mode)
            .replace("@DIR@", &root.join("seen").display().to_string());
        let mut cfg = test_config();
        cfg.antigravity_bin = write_fake_claude(&script).display().to_string();
        cfg.state_dir = Some(root.join("state").display().to_string());
        cfg.home = root.display().to_string();
        cfg.vault = root.join("vault").display().to_string();
        cfg.harnesses = Arc::new(HarnessRegistry::for_models(
            KNOWN_HARNESS_IDS.iter().copied(),
        ));
        let broker = Arc::new(LockBroker::new());
        let listener = bind_broker(&cfg.writelock_socket().expect("a state directory"))
            .expect("the broker's socket");
        tokio::spawn(serve_broker(listener, broker.clone()));
        let jobs = Arc::new(JobStore::new(
            Duration::from_secs(cfg.job_ttl_secs),
            Duration::from_secs(cfg.retrieval_grace_secs),
            None,
        ));
        jobs.stream_register("turn");
        Rig {
            root,
            cfg,
            broker,
            jobs,
        }
    }

    fn seen(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join("seen").join(name)).unwrap_or_default()
    }

    fn spawned_nothing(&self) -> bool {
        !self.root.join("seen/pid").exists()
    }

    fn lock(&self, helper: &str) -> WriteLockChild {
        WriteLockChild {
            socket: self.cfg.writelock_socket().unwrap(),
            turn: "turn".to_string(),
            conversation: "conversation".to_string(),
            helper: helper.into(),
            rules_root: None,
        }
    }

    async fn turn(
        &self,
        key: &str,
        session: Option<&str>,
        wl: Option<&WriteLockChild>,
    ) -> Result<(String, Option<String>, ShadowUsage), ApiError> {
        let mut m = ActiveModel::ambient();
        m.id = "gemini-test".to_string();
        m.harness = ANTIGRAVITY_ID.to_string();
        m.level = match wl {
            Some(_) => Capability::Write,
            None => Capability::Read,
        };
        m.env = Some((
            "https://generativelanguage.googleapis.com/v1beta/openai".to_string(),
            key.to_string(),
            "gemini-helium".to_string(),
        ));
        let out = run_claude_streaming(
            &self.cfg,
            "count",
            session,
            &self.jobs,
            "turn",
            &m,
            self.cfg.harnesses.serving(&m),
            &SpawnedSessions::new(),
            wl,
            None,
            None,
            &TurnTrace::from_cfg(&self.cfg),
        )
        .await;
        self.broker.release_turn("turn");
        out
    }

    /// Wait, without a limit that could make a slow machine fail, until `what` is true.
    async fn until(&self, what: impl Fn(&Rig) -> bool) {
        while !what(self) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn streamed(&self) -> String {
        self.jobs.stream_snapshot("turn").unwrap_or_default()
    }
}

fn why(out: Result<(String, Option<String>, ShadowUsage), ApiError>) -> String {
    out.expect_err("this turn must not be reported as a success")
        .1
}

/// Every file under `dir`, read as text.
fn all_text(dir: &Path) -> String {
    let mut out = String::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => out += &all_text(&e.path()),
            _ => out += &String::from_utf8_lossy(&std::fs::read(e.path()).unwrap_or_default()),
        }
    }
    out
}

/// The text is with the client while the child is still working, the tokens are the sum of the
/// turn's own steps (the CLI's `result` totals cover the whole conversation), and the key is in
/// nothing the child was given.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_streams_is_counted_once_and_never_shows_the_key() {
    let rig = Rig::new("plain");
    let (out, ()) = tokio::join!(rig.turn(KEY, None, None), async {
        rig.until(|r| r.streamed().contains("FIRST")).await;
        assert!(!rig.streamed().contains("SECOND"));
        std::fs::write(rig.root.join("seen/go"), "").unwrap();
    });
    let (text, session, usage) = out.expect("the turn completes");
    assert_eq!(text, "FIRST SECOND");
    assert_eq!(rig.streamed(), "FIRST SECOND");
    assert!(session.is_some());
    assert_eq!(usage.input_tokens, Some(300));
    // Thinking is already inside the output, so it is not added again.
    assert_eq!(usage.output_tokens, Some(100));
    assert_eq!(usage.cache_read_input_tokens, Some(12));

    let given = all_text(&rig.root.join("seen"));
    assert!(given.contains("GEMINI_API_KEY="), "the child was recorded");
    assert!(given.contains("proceed-in-sandbox"), "and so was its home");
    assert!(!given.contains(KEY), "the key reached the child");
    assert!(!all_text(&rig.root.join("state")).contains(KEY));
}

/// A bridge that has just started finds the conversation on disk, and hands the CLI its id.
#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_is_resumed_from_disk_and_a_lost_one_is_refused() {
    let rig = Rig::new("plain");
    std::fs::write(rig.root.join("seen/go"), "").unwrap();
    let (_, sid, _) = rig.turn(KEY, None, None).await.expect("the first turn");
    let sid = sid.expect("an id");
    let _ = std::fs::remove_dir_all(rig.root.join("seen/home"));
    let (_, again, _) = rig.turn(KEY, Some(&sid), None).await.expect("the second");
    assert_eq!(again.as_deref(), Some(sid.as_str()));
    assert!(rig.seen("args").contains(&format!("--conversation\n{sid}")));

    // The state is gone. A blank conversation under the old name is the one wrong answer.
    std::fs::remove_dir_all(antigravity_home_base(&rig.cfg)).unwrap();
    std::fs::remove_file(rig.root.join("seen/pid")).unwrap();
    let why = why(rig.turn(KEY, Some(&sid), None).await);
    assert!(why.contains("is not on this host"), "{why}");
    assert!(rig.spawned_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_key_is_a_loud_failure_and_starts_no_child() {
    let rig = Rig::new("cut");
    let why = why(rig.turn("  ", None, None).await);
    assert!(why.contains("no Gemini API key is configured"), "{why}");
    assert!(rig.spawned_nothing());
}

/// The CLI exits 0 and says SUCCESS. What it narrated on the way is not an answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_success_with_no_answer_is_a_failure() {
    let why = why(Rig::new("silent").turn(KEY, None, None).await);
    assert!(why.contains("without an answer"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_that_stops_half_way_is_a_failure() {
    let why = why(Rig::new("cut").turn(KEY, None, None).await);
    assert!(why.contains("ended with no result"), "{why}");
}

/// A refused key and a spent quota each say which they are.
#[tokio::test(flavor = "multi_thread")]
async fn a_bad_key_and_a_rate_limit_are_told_apart() {
    let key = why(Rig::new("badkey").turn(KEY, None, None).await);
    assert!(key.contains("could not use the Gemini API key"), "{key}");
    let limit = why(Rig::new("limit").turn(KEY, None, None).await);
    assert!(limit.contains("rate limit"), "{limit}");
}

/// **THE CLI IGNORES A HOOK THAT DID NOT RUN, SO THE BRIDGE MUST NOT.** One write, four ways for
/// its hook to go: it runs and the turn stands; it is never started, it dies, or its program is
/// missing, and each of those fails the turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_no_hook_saw_fails_the_turn() {
    let hook = env!("CARGO_BIN_EXE_jesse-hook");
    let rig = Rig::new("hooked");
    let out = rig.turn(KEY, None, Some(&rig.lock(hook))).await;
    assert!(out.is_ok(), "{out:?}, the hook said {}", rig.seen("hook"));

    for (mode, helper) in [
        ("unhooked", hook),
        ("hooked", "false"),
        ("hooked", "/nonexistent/jesse-hook"),
    ] {
        let rig = Rig::new(mode);
        let why = why(rig.turn(KEY, None, Some(&rig.lock(helper))).await);
        assert!(why.contains("never saw it"), "{mode} {helper}: {why}");
    }
}

/// Files the CLI would load from the working directory run outside its sandbox.
#[tokio::test(flavor = "multi_thread")]
async fn a_working_directory_with_hooks_of_its_own_is_refused() {
    let rig = Rig::new("cut");
    std::fs::create_dir(rig.root.join("vault/.agents")).unwrap();
    std::fs::write(rig.root.join("vault/.agents/hooks.json"), "{}").unwrap();
    let why = why(rig.turn(KEY, None, None).await);
    assert!(why.contains("outside its sandbox"), "{why}");
    assert!(rig.spawned_nothing());
}

/// Stopping a turn drops its future. The child and what the child started both go.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_turn_leaves_no_process() {
    let rig = Rig::new("stuck");
    tokio::select! {
        out = rig.turn(KEY, None, None) => panic!("it cannot finish: {out:?}"),
        () = rig.until(|r| r.streamed().contains("FIRST")) => {}
    }
    for who in ["pid", "child"] {
        let pid: i32 = rig.seen(who).trim().parse().expect("a pid");
        rig.until(|_| !pid_alive(pid)).await;
    }
}

/// The helper answers `deny` on every error of its own, with exit 0: this CLI reads any other
/// ending as leave to go on.
#[test]
fn a_hook_that_cannot_decide_says_deny() {
    use std::io::Write;
    let ask = |args: &[&str], payload: &[u8]| {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_jesse-hook"))
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the helper starts");
        // One that refuses its arguments never reads this, and a closed pipe is no failure here.
        let _ = child.stdin.take().unwrap().write_all(payload);
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{args:?}: {:?}", out.status);
        String::from_utf8(out.stdout).unwrap()
    };
    let write = br#"{"stepIdx":1,"cwd":"/tmp","toolCall":{"name":"write_file","args":{"Path":"/tmp/x/a.md","Content":"x"}}}"#;
    let lock = [
        "--harness",
        "antigravity",
        "--event",
        "pre",
        "--socket",
        "/nonexistent/broker.sock",
        "--turn",
        "t",
        "--conversation",
        "c",
        "--guard-write",
        "/tmp/x",
    ];
    let guard = [
        "guard",
        "--harness",
        "antigravity",
        "--guard-read",
        "/tmp/x",
    ];
    let cases: [(&str, &[&str], &[u8]); 7] = [
        ("no broker", &lock, write),
        ("no payload", &lock, b""),
        ("not JSON", &lock, b"\xff\xfe{"),
        ("no tool call", &lock, b"{}"),
        (
            "bad arguments",
            &["--harness", "antigravity", "--nope"],
            write,
        ),
        ("the guard, not JSON", &guard, b"nonsense"),
        ("the guard, a write on a read turn", &guard, write),
    ];
    for (what, args, payload) in cases {
        let said = ask(args, payload);
        let v: serde_json::Value =
            serde_json::from_str(&said).unwrap_or_else(|e| panic!("{what}: {e} in {said:?}"));
        assert_eq!(v["decision"], "deny", "{what}");
    }
}
