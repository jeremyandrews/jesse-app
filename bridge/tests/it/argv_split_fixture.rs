//! **THE ARGV FIXTURE: PROOF THAT THE TRAIT SPLIT MOVED NOTHING.**
//!
//! `bridge/tests/fixtures/argv-before-split.json` was generated on `main`, BEFORE the
//! `Harness`/`SpawnedHarness`/`InProcessHarness` split, and committed unchanged. This test
//! rebuilds the same children through the same builders on the post-split code and asserts
//! byte equality against it.
//!
//! **Why a committed fixture rather than an in-repo comparison.** The golden argv tests in
//! `harness/claude_code.rs` already pin what the CLI is handed, and they are excellent —
//! but they live in the same commit as the change, so a refactor that moved a flag and
//! updated the golden in the same breath would pass them. A fixture generated on the parent
//! commit cannot be rationalised: it is what the shipped bridge actually spawned, and the
//! only way to make this test green is to not have changed anything.
//!
//! **What is captured, and what is deliberately not.** The full argv, the working
//! directory, and the NAMES of the environment variables each child carries — never their
//! VALUES. A Codex provider turn carries its API key in the environment (that is the whole
//! point of `CODEX_PROVIDER_KEY_ENV`: the argv names the variable, the value never reaches
//! a process listing), and a fixture that recorded env values would write a secret into the
//! repository the first time somebody regenerated it on a configured host. The ambient
//! children here carry no secret at all, which is exactly why the rule has to be in the
//! capture function rather than in a reviewer's head.
//!
//! **Two kinds of argument, and why one of them is hashed.** Most arguments are stored
//! verbatim, because a fixture a reviewer cannot read is a fixture nobody reviews. An
//! argument that is LONG or carries a URL is stored as its SHA-256 instead, and that is not
//! squeamishness: both harnesses' main-turn argv embeds the MCP server set, which names the
//! Home Assistant endpoint by address. `scripts/ci-guards.sh` refuses personal
//! infrastructure in tracked files and exempts exactly ONE line in the whole tree for that
//! address — the source const it genuinely has to live in — so a fixture repeating it six
//! more times would either fail the guard or force the exemption wider, and a JSON file
//! cannot carry the per-line marker in any case.
//!
//! **Hashing costs nothing this test needs.** A digest is exact: one byte moves anywhere in
//! that argument and the hex changes, which is the entire claim being made. What it costs is
//! the shape of a failure message, and the reader gets that back from the arguments around
//! it — the flag that introduces a hashed value is right beside it, verbatim.
//!
//! **The config is fixed, not `test_config()`'s.** `test_config()` points the vault at
//! `std::env::temp_dir()`, which is `/var/folders/…` on macOS and `/tmp` on Linux, and the
//! vault path appears verbatim in both harnesses' argv (Claude Code's `Read(./**)` scope,
//! Codex's `-C` and its `writable_roots`). A fixture built on that would be a fixture that
//! only ever passes on the machine that wrote it.
//!
//! **REGENERATED ONCE, in bridge 0.115.0, and here is exactly what moved.** The file is no
//! longer the pre-split capture byte for byte, so the claim above has to be restated rather
//! than left to imply more than it now proves. Three arguments changed and ONLY on Claude
//! Code's three main-turn sites (`main-read`, `main-write`, `main-write-resume`):
//!
//!   * `--add-dir /vault/.jesse-inbound` appears, because the inbound-document server stages
//!     files MID-TURN and a grant decided at build time cannot be conditional on a fetch that
//!     has not happened yet.
//!   * the `--mcp-config` digest moved, because that set gained the `inbound` server.
//!   * the `--allowedTools` digest moved on the two WRITE sites, because two tool names were
//!     granted.
//!
//! Nothing else moved: not Codex, not the diet, title or vault-QA children, not a `cwd`, not
//! an `env_keys` list. That is the whole claim of 0.115.0's containment change, and this
//! file is where it is checkable — the diff between the two captures is the evidence, and
//! anyone regenerating again should produce one just as short or stop and explain why.
//!
//! **REGENERATED AGAIN, in bridge 0.121.0, and this one is not short — because the change is
//! a TRANSPORT, not a flag.** Codex stopped answering turns as `codex exec --json` and
//! started driving `codex app-server`, so every Codex row's argv is different by design:
//!
//!   * `exec`, `--json`, `--skip-git-repo-check`, `--ignore-user-config` and `--ignore-rules`
//!     are gone — the first two are `exec` concepts with no App Server meaning, and the last
//!     three are `exec` flags the App Server does not define, each replaced by something
//!     stated in `build_codex_args` (nothing needed, a structural guarantee, and a refusal).
//!   * the positional `PROMPT` is gone: it travels in a `turn/start` request now, which is
//!     also why the `main-*-resume` rows no longer carry `exec resume <id>` and are now
//!     BYTE-IDENTICAL to their non-resume siblings.
//!   * `-c features.apps=false` appears, turning off an MCP server the App Server starts on
//!     every thread and nothing in this bridge asked for.
//!   * `app-server --listen stdio://` closes every Codex argv (the URL is hashed, like every
//!     other URL-bearing argument here).
//!
//! **The claim this file still makes, and it is the one that matters:** the CLAUDE CODE rows
//! are byte-for-byte unchanged, and no Codex row gained a containment argument or lost one.
//! Every `-c` override in the old capture is in the new one, in the same order.
//!
//! **REGENERATED AGAIN, in bridge 0.145.0, and this one is short — ONE site and THIRTEEN
//! arguments.** `codex/main-read` and nothing else. Every changed argument is an
//! `enabled_tools` line, every one of them NARROWS, and the argv is the same length before and
//! after: 135 arguments, none gained, none lost.
//!
//! This capture is the defect, preserved. `Codex::command` built the grant from
//! `cfg.allowed_tools` — the MAIN TURN's list — whatever row it was spawning, so a Codex child
//! at `Read` (the vault-QA child, the shadow child, the today-brief child) carried Slack's six
//! reads, GitHub's twenty-five, Google's sixteen, Proxmox's sixty-eight and the rest, while the
//! Claude Code child at the same row carried `READ_ALLOWED_TOOLS` — qmd's four and nothing
//! else. The old capture names those grants; the new one has `[]` for all thirteen non-qmd
//! servers and keeps qmd's four. `row_allowed_tools` is now what both harnesses ask.
//!
//! Everything else is byte-for-byte: every Claude Code row, `codex/main-write`,
//! `codex/main-write-resume`, and the diet, title and vault-QA children.
//!
//! **REGENERATED AGAIN, in bridge 0.146.0, and this one touches BOTH harnesses — the first
//! regeneration that does.** Six sites moved and six did not: `main-read`, `main-write` and
//! `main-write-resume` on each harness changed; `diet`, `title` and `vaultqa` are byte-for-byte
//! identical on both. That split is the claim: `kubernetes` is a MAIN-TURN server and nothing
//! else was allowed to drift while it was added.
//!
//! On Claude Code, no argument was gained or lost — 21/19/21 arguments before and after. Two
//! digests moved:
//!
//!   * the `--mcp-config` digest on all three, because the set gained `kubernetes` (17 → 18).
//!   * the `--allowedTools` digest on the two WRITE sites, because twenty tool names were
//!     granted. `main-read` keeps its digest, and that is the assertion worth reading: a
//!     read-row child gets `READ_ALLOWED_TOOLS` — qmd's four — so a cluster server appearing in
//!     its MCP set must NOT move its grant.
//!
//! On Codex the argv GREW by eight arguments on each of the three sites (135 → 143, 143 → 151,
//! 143 → 151): four `-c mcp_servers.kubernetes.*` pairs, since Codex takes its server set as
//! `-c` lines rather than one JSON blob. `command`, `args` and `default_tools_approval_mode`
//! are verbatim and readable; `enabled_tools` is `[]` on `main-read` — the same read-row rule
//! as above, visible here as a literal empty list — and hashed on the two write sites.
//!
//! Codex gaining a server is the part that cost something, and it cost it outside this file:
//! it moved Codex's row labels and orphaned both operator `[[accepted]]` blocks in
//! `containment-codex.toml`. See the 0.146.0 changelog entry.
//!
//! **REGENERATED AGAIN, in bridge 0.163.0, for `rybbit`, and only on Claude Code.** Three
//! sites moved (`main-read`, `main-write`, `main-write-resume`) and gained or lost no argument:
//! the `--mcp-config` digest moved on all three and the `--allowedTools` digest on the two
//! write sites only, while `main-read` keeps its grant digest because a read-row child still
//! gets qmd's four tools. Every Codex row is byte for byte unchanged, because `rybbit` is
//! withheld from Codex until its battery is re-run.
//!
//! **AND AGAIN, in bridge 0.164.0, for `tag1`, on Claude Code only, on the same three sites
//! and the same two digests per site as 0.163.0.** Every Codex row is byte for byte unchanged:
//! `tag1` is withheld from Codex too.
//!
//! **AND AGAIN, in bridge 0.165.0, on Codex only, when the five servers it had been kept off
//! landed together.** `codex/main-read`, `codex/main-write` and `codex/main-write-resume` each
//! grew by forty-six arguments (143 → 189, 151 → 197, 151 → 197): the `-c mcp_servers.*` lines
//! for `build`, `places`, `inbound`, `rybbit` and `tag1`. `env_vars` and `bearer_token_env_var`
//! name variables and never carry a value; the one literal is `inbound`'s
//! `env={JESSE_INBOUND_HARNESS="codex"}`. `enabled_tools` is `[]` on `main-read`, as for every
//! server but qmd. Every Claude Code row and every non-main Codex row is byte for byte
//! unchanged.
//!
//! **AND AGAIN, in bridge 0.166.0, for `plex`, on BOTH harnesses' three main sites.** Claude
//! Code's three gained or lost no argument: the `--mcp-config` digest moved on all three and the
//! `--allowedTools` digest on the two write sites only. Codex's three each grew by eight
//! arguments (189 → 197, 197 → 205, 197 → 205): `command`, `args`, `enabled_tools` and
//! `default_tools_approval_mode` for `plex`, and NO `env_vars` or `env`, because the `plex-mcp`
//! launcher reads its own URL and token. Every non-main row on either harness is byte for byte
//! unchanged.
//!
//! **AND AGAIN, in bridge 0.167.0, for `clockify`, on BOTH harnesses' three main sites.**
//! Claude Code's three gained or lost no argument: the `--mcp-config` digest moved on all three
//! and the `--allowedTools` digest on the two write sites only. Codex's three each grew by eight
//! arguments (197 → 205, 205 → 213, 205 → 213): `url`, `env_http_headers`, `enabled_tools` and
//! `default_tools_approval_mode` for `clockify`. `env_http_headers` names the header and the
//! variable, never the key, and there is no `bearer_token_env_var`, because Clockify rejects a
//! bearer. Every non-main row on either harness is byte for byte unchanged.
//!
//! **AND AGAIN, in bridge 0.169.0, for `house`, on Claude Code's two write sites only.** Their
//! `--allowedTools` digest moved because the grant gained the twenty-four `mcp__house__*`
//! tools. Nothing else moved: the fixture's config has no `[house]` table, so the rendered
//! `--mcp-config` drops the `house` entry and is byte for byte the twenty-two-server set on
//! every site, Codex's argv gains nothing, and no child gains `JESSE_HOUSE_TOKEN`. The house
//! rendering itself is pinned by the unit tests in `src/house.rs`.
//!
//! **AND AGAIN, in bridge 0.173.0, for `healthdb`, on Claude Code's two write sites only.** Their
//! `--allowedTools` digest moved because the grant gained `mcp__healthdb__healthdb_query` and
//! `mcp__healthdb__healthdb_schema`. Nothing else moved: the fixture's config has no `[healthdb]`
//! `ro_url_file`, so the rendered `--mcp-config` drops the `healthdb` entry (and `house`) and is
//! still the twenty-two-server set on every site, Codex's argv gains nothing, and no child gains
//! a `JESSE_HEALTHDB_*` variable. The rendering is pinned by the unit tests in
//! `src/healthquery.rs`.
//!
//! **AND AGAIN, in bridge 0.175.0, for `clockify-rs`, on both harnesses' three main sites only.**
//! `clockify-rs` is unconditional, so Claude Code's rendered `--mcp-config` digest moved on all
//! three main sites (the twenty-two-server set plus `clockify-rs`) and its two write sites'
//! `--allowedTools` digest moved for the twelve `mcp__clockify-rs__*` grants. Codex's three main
//! sites gained ten arguments each: the launcher command, empty args, `JESSE_CLOCKIFY_API_KEY`
//! forwarded BY NAME in `env_vars`, `enabled_tools` (empty on the read site, the twelve tools on
//! the write sites) and the approve mode. No other site moved.
//!
//! **AND AGAIN, in bridge 0.176.0, for the hosted `clockify` server's retirement, on both
//! harnesses' three main sites only.** Claude Code's rendered `--mcp-config` digest moved on all
//! three main sites (the server's declaration is gone) and its two write sites' `--allowedTools`
//! digest moved for the thirteen removed `mcp__clockify__*` grants. Codex's three main sites lost
//! eight arguments each: the url, the `env_http_headers` key route, `enabled_tools` and the
//! approve mode. No other site moved.
//!
//! **AND AGAIN, in bridge 0.180.0, for `runn-rs`, on both harnesses' three main sites only.**
//! `runn-rs` is unconditional, so Claude Code's rendered `--mcp-config` digest moved on all
//! three main sites and its two write sites' `--allowedTools` digest moved for the thirteen
//! `mcp__runn-rs__*` grants. Codex's three main sites gained ten arguments each: the launcher
//! command, empty args, `JESSE_RUNN_API_TOKEN` forwarded BY NAME in `env_vars`, `enabled_tools`
//! (empty on the read site, the thirteen tools on the write sites) and the approve mode. No
//! other site moved.
//!
//! **AND AGAIN, in bridge 0.182.0, for `google-sheets`, on both harnesses' three main sites
//! only.** `google-sheets` is unconditional, so Claude Code's rendered `--mcp-config` digest
//! moved on all three main sites and its two write sites' `--allowedTools` digest moved for the
//! thirteen `mcp__google-sheets__*` grants. Codex's three main sites gained ten arguments each:
//! the `workspace-mcp-sheets` launcher, its five arguments, the client pair and the account
//! forwarded BY NAME in `env_vars`, `enabled_tools` (empty on the read site, the thirteen tools
//! on the write sites) and the approve mode. No other site moved.
//!
//! **AND AGAIN, in bridge 0.186.0, for `devjob`, on Claude Code's two write sites only.** The
//! server is `in_process` and renders into no gateway-off config, so no `--mcp-config` digest
//! moved and no Codex site moved at all (Codex's `enabled_tools` names only servers its config
//! loads). The two write sites' `--allowedTools` digest moved for the three `mcp__devjob__*`
//! grants. No other site moved.
//!
//! **AND AGAIN, in bridge 0.188.0, for `kubernetes-cloud` and `Bash(kc-burst:*)`, on both
//! harnesses' three main sites only.** `kubernetes-cloud` is unconditional, so Claude Code's
//! rendered `--mcp-config` digest moved on all three main sites and its two write sites'
//! `--allowedTools` digest moved for the twenty `mcp__kubernetes-cloud__*` grants and the
//! `kc-burst` shell verb. Codex's three main sites gained eight arguments each: the
//! `jesse-k8s-cloud-mcp` launcher, its `--toolsets core,config` argv, `enabled_tools` (empty on
//! the read site, the twenty tools on the write sites) and the approve mode; no `env_vars`, as
//! for `kubernetes`, because the launcher supplies `KUBECONFIG`. No other site moved.
//!
//! **AND AGAIN, in bridge 0.191.0, for `Bash(node vault/roll-living-notes.js --daily)`, on
//! Claude Code's two write sites only.** `main-write` and `main-write-resume` moved their
//! `--allowedTools` digest for the one exact-form grant and gained or lost no argument. No
//! `--mcp-config` digest moved, and no Codex site moved, because a `Bash(...)` grant never
//! reaches Codex. No other site moved.
//!
//! **AND AGAIN, in bridge 0.193.0, for Google Docs on `google-sheets`, on both harnesses' three
//! main sites only.** The row's arguments became `--tools sheets docs drive`, so Claude Code's
//! rendered `--mcp-config` digest moved on all three main sites and its two write sites'
//! `--allowedTools` digest moved for the ten new `mcp__google-sheets__*` grants. Codex's three
//! main sites changed their `google-sheets.args` value and the two write sites their
//! `enabled_tools` digest; no site gained or lost an argument. No other site moved.
//!
//! **AND AGAIN, in bridge 0.194.0, for `copy_drive_file` on `google-sheets`.** The two write
//! sites only: Claude Code's `--allowedTools` digest and Codex's `google-sheets`
//! `enabled_tools` digest moved for the one new grant. No read or basic site moved, and no
//! site gained or lost an argument.
//!
//! **AND AGAIN, in bridge 0.197.0, for `devjob_reply` and `devjob_cancel`, on Claude Code's two
//! write sites only.** `main-write` and `main-write-resume` moved their `--allowedTools` digest for
//! the two new `mcp__devjob__*` grants. No `--mcp-config` digest moved and no Codex site moved
//! (`devjob` is `in_process` and renders into no gateway-off config). No other site moved.
//!
//! **AND AGAIN, in bridge 0.207.0, for the attribution hooks, on every site of both harnesses,
//! and only in `env_keys`.** Each child's `env_keys` gained `GIT_CONFIG_COUNT`,
//! `GIT_CONFIG_KEY_0` and `GIT_CONFIG_VALUE_0`, which point its git at the bridge's hooks
//! (`core.hooksPath`). No argv moved: the fixture's state dir holds no installed settings file,
//! so no `--settings` is added. No `cwd` moved.
//!
//! **AND AGAIN, in bridge 0.211.0, for `devjob_review` and `devjob_review_reply`, on Claude
//! Code's two write sites only.** `main-write` and `main-write-resume` moved their
//! `--allowedTools` digest for the two new `mcp__devjob__*` grants. No `--mcp-config` digest
//! moved and no Codex site moved, for the reason 0.197.0 gives. No other site moved.
//! Regenerate with no `GIT_CONFIG_*` in the environment (a Studio run's own shell has them),
//! or the `env_keys` of every site shift by the ambient count.
//!
//! **AND AGAIN, in bridge 0.215.0, for `housedb`, on Claude Code's two write sites only.**
//! `main-write` and `main-write-resume` moved their `--allowedTools` digest for
//! `mcp__housedb__housedb_query` and `mcp__housedb__housedb_schema`. Nothing else moved, for
//! `healthdb`'s 0.173.0 reason: the fixture's config has no `[housedb]` table, so the rendered
//! `--mcp-config` drops the `housedb` entry, Codex's argv gains nothing, and no child gains a
//! `JESSE_HOUSEDB_*` variable. The rendering is pinned by the unit tests in
//! `src/housequery.rs` and `src/harness/claude_code.rs`. Regenerated with no `GIT_CONFIG_*` in
//! the environment.
//!
//! **AND AGAIN, in bridge 0.217.0, for `devjob_priority`, on Claude Code's two write sites only.**
//! `main-write` and `main-write-resume` moved their `--allowedTools` digest for the one new
//! `mcp__devjob__*` grant, for the reason 0.197.0 gives. No other site moved.
//!
//! **AND AGAIN, in bridge 0.249.0, for `add_reminder_note`, on both harnesses' two write sites.**
//! Claude Code's `main-write` and `main-write-resume` moved their `--allowedTools` digest for the
//! one new `mcp__reminders__*` grant; Codex's two write sites moved their
//! `mcp_servers.reminders.enabled_tools` line, now five tools and so long enough to be hashed.
//! No other site moved, and no child gained an argument or a variable.
//!
//! **AND AGAIN, in bridge 0.251.0, for `attach_file` on `inbound`.** Claude Code's `main-write`
//! and `main-write-resume` moved their `--allowedTools` digest for `mcp__inbound__attach_file`.
//! Codex's three main sites moved the hashed `mcp_servers.inbound.env_vars` line, which gained
//! the four names the tool reads (`JESSE_ARTIFACT_DIR` and the three `JESSE_MAX_ARTIFACT*`
//! caps; names only, the values are set per turn), and its two write sites' `inbound`
//! `enabled_tools` gained `attach_file`. No `--mcp-config` digest moved, no site gained or
//! lost an argument, and no `env_keys` moved: the fixture's children have no staging directory.
//! Regenerated with no `GIT_CONFIG_*` in the environment.
//!
//! **AND AGAIN, in bridge 0.253.0, for `whatsapp-staleness.js` and `conversations_unreads`, on
//! both harnesses' two write sites.** Claude Code's `main-write` and `main-write-resume` moved
//! their `--allowedTools` digest for `Bash(node vault/whatsapp-staleness.js:*)` and
//! `mcp__slack__conversations_unreads`; Codex's two write sites moved their hashed
//! `mcp_servers.slack.enabled_tools` line, which gained `conversations_unreads`. No other site
//! moved, and no child gained an argument or a variable. Regenerated with no `GIT_CONFIG_*` in
//! the environment.
//!
//! **AND AGAIN, in bridge 0.258.0, for `search`, on both harnesses' three main sites.** Claude
//! Code's `main-read`, `main-write` and `main-write-resume` moved their `--mcp-config` digest
//! for the new `search` entry, and the two write sites moved their `--allowedTools` digest for
//! `mcp__search__web_search`. Codex's three main sites each grew by ten arguments (245 → 255,
//! 253 → 263, 253 → 263): the `-c mcp_servers.search.*` lines for `command`, `args`,
//! `env_vars` (hashed; it names the nine `JESSE_SEARCH_*` variables and `JESSE_STATE_DIR`,
//! never a value), `enabled_tools` (`[]` on `main-read`, `["web_search"]` on the write sites)
//! and `default_tools_approval_mode`. No other site moved. Regenerated with no `GIT_CONFIG_*`
//! in the environment.
//!
//! **AND AGAIN, in bridge 0.274.0, for the third spawned harness, `antigravity`.** Its rows are
//! new, and no row of the other two moved. Most of its boundary is in files and not in arguments:
//! `bridge/golden/capability-args.json` and the containment record pin that half.
//!
//! To regenerate — which should only ever happen alongside a DELIBERATE argv change, in the
//! same commit as its changelog entry: `JESSE_ARGV_FIXTURE_WRITE=1 cargo test --test
//! argv_split_fixture`.
use crate::common;

use jesse_bridge::*;
use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::process::Command;

/// A FIXED turn id. `TurnRequest` gained one when the direct harness landed; it reaches no
/// argv, no env var and no file on either spawned harness, which is exactly what this fixture
/// proves by still matching the pre-split capture byte for byte.
const TURN_ID: &str = "fixture-turn";

/// The fixture path, relative to the crate root.
fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/argv-before-split.json")
}

/// The resume id the `main-*-resume` rows are built with. Named because it is now a
/// PRECONDITION as well as an argument: Codex's builder refuses a turn whose thread has no
/// saved rollout, so [`seed_codex_rollout`] has to put one where the lookup will find it.
const RESUME_SESSION: &str = "sess-1";

/// Give the Codex builder a home holding `RESUME_SESSION`'s rollout, in the layout codex-cli
/// writes.
///
/// **This changes nothing this fixture captures**, which is the point of doing it here rather
/// than weakening the assertion: the home is an env VALUE, and values are never recorded. It
/// exists because since bridge 0.120.0 a resumed Codex turn runs in the home that thread's
/// rollout is in, and a turn whose thread is nowhere is refused outright — so without a
/// rollout on disk the `main-write-resume` row could not be BUILT at all, and the resume
/// argv this file exists to pin would stop being covered.
fn seed_codex_rollout(cfg: &Config) {
    let dir = codex_home_base(cfg)
        .join("fixture-home")
        .join("sessions/2026/09/05");
    std::fs::create_dir_all(&dir).expect("the rollout directory");
    std::fs::write(
        dir.join(format!(
            "rollout-2026-09-05T00-00-00-{RESUME_SESSION}.jsonl"
        )),
        format!(
            "{}\n",
            json!({ "type": "session_meta", "payload": { "session_id": RESUME_SESSION } })
        ),
    )
    .expect("the rollout");
}

/// What an Antigravity child needs before it can be built: directories that exist, a saved
/// conversation to resume, a key and the hook helper. Paths under `state_dir`, which
/// [`capture_antigravity`] takes out again.
fn antigravity_fixture(cfg: &Config) -> (Config, ActiveModel, WriteLockChild) {
    let root = PathBuf::from(cfg.state_dir.as_ref().expect("a state directory"))
        .canonicalize()
        .expect("it exists");
    let mut cfg = cfg.clone();
    cfg.vault = root.join("vault").display().to_string();
    cfg.scratch_dir = Some(root.join("scratch").display().to_string());
    let saved = antigravity_home_base(&cfg).join("fixture-home/.gemini/antigravity-cli");
    for d in [
        root.join("vault"),
        root.join("scratch"),
        saved.join("conversations"),
    ] {
        std::fs::create_dir_all(d).expect("a fixture directory");
    }
    std::fs::write(saved.join(format!("conversations/{RESUME_SESSION}.db")), "")
        .expect("the saved conversation");
    let mut model = ActiveModel::ambient();
    model.env = Some((
        "https://gemini.invalid/v1beta/openai".to_string(),
        "key".to_string(),
        "slug".to_string(),
    ));
    let lock = WriteLockChild {
        socket: "/broker.sock".into(),
        turn: TURN_ID.to_string(),
        conversation: "fixture".to_string(),
        helper: "/jesse-hook".into(),
        rules_root: None,
    };
    (cfg, model, lock)
}

/// [`capture`], without what varies by host: the scratch root in `cwd`, and the few variables
/// this harness hands on only when the bridge itself has them.
fn capture_antigravity(cmd: &Command, cfg: &Config) -> Value {
    let root = PathBuf::from(&cfg.vault);
    let root = root.parent().expect("a parent").display().to_string();
    let mut v = capture(cmd);
    v["cwd"] = json!(v["cwd"].as_str().unwrap_or_default().replace(&root, ""));
    if let Some(keys) = v["env_keys"].as_array_mut() {
        keys.retain(|k| {
            !["PATH", "LANG", "LC_ALL", "TZ", "USER", "LOGNAME", "SHELL"]
                .iter()
                .any(|h| k == h)
        });
    }
    v
}

/// A config whose every argv-visible value is FIXED, so the capture is identical on every
/// machine. `state_dir` is a real temp directory because Codex's builder creates a
/// `CODEX_HOME` under it — that path is an env VALUE, so it is never captured.
fn fixture_config() -> Config {
    let mut cfg = common::test_config();
    cfg.home = "/home/tester".to_string();
    cfg.vault = "/vault".to_string();
    cfg.scratch_dir = Some("/scratch".to_string());
    let state = std::env::temp_dir().join(format!("jesse-argv-fixture-{}", std::process::id()));
    std::fs::create_dir_all(&state).expect("state dir");
    cfg.state_dir = Some(state.to_string_lossy().into_owned());
    // BOTH harnesses, so the fixture covers both. `for_models` is the same door the real
    // registry goes through, so this exercises the constructors that actually ship.
    cfg.harnesses = std::sync::Arc::new(HarnessRegistry::for_models(
        KNOWN_HARNESS_IDS.iter().copied(),
    ));
    cfg
}

/// One argument as the fixture stores it: verbatim, or its SHA-256 when it is long or
/// carries a URL. See the module comment for why the second case exists.
///
/// The rule is deliberately about the ARGUMENT's shape rather than about its content: a
/// content test ("does this look like an address") would have to be kept in step with the
/// guard's denylist, and would go quietly stale the day a new server is added to the set.
/// Long-or-URL catches the MCP config blob and every `-c mcp_servers.*.url=` override
/// without knowing anything about what is inside them.
fn arg_repr(a: &str) -> String {
    if a.len() > 120 || a.contains("://") {
        format!("sha256:{}", sha256_hex(a.as_bytes()))
    } else {
        a.to_string()
    }
}

/// Argv, cwd, and env KEYS — never env values. See the module comment.
fn capture(cmd: &Command) -> Value {
    let argv: Vec<String> = cmd
        .as_std()
        .get_args()
        .map(|s| arg_repr(&s.to_string_lossy()))
        .collect();
    let mut env_keys: Vec<String> = cmd
        .as_std()
        .get_envs()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    env_keys.sort();
    let cwd = cmd
        .as_std()
        .get_current_dir()
        .map(|p| p.display().to_string());
    json!({ "argv": argv, "env_keys": env_keys, "cwd": cwd })
}

/// Every `TurnRequest` builder, for every registered harness.
///
/// The three routed-job builders live in `harness/mod.rs` (their contract is the JOB's, not
/// any harness's); `main_turn_request` lives with the Claude Code harness but is the request
/// every main turn is built from, and it is covered at both capabilities and both resume
/// shapes because `--resume` / `exec resume` is the one place a Codex argv has already
/// broken once.
fn rows() -> Value {
    let cfg = fixture_config();
    seed_codex_rollout(&cfg);
    let (agy_cfg, agy_model, agy_lock) = antigravity_fixture(&cfg);
    let mut out = serde_json::Map::new();
    for id in KNOWN_HARNESS_IDS {
        let harness = cfg.harnesses.get(id).expect("registered");
        // THE ONE MECHANICAL DIFFERENCE ACROSS THE SPLIT, and the reason this file's
        // generator half was rewritten while the fixture was not: building a child is now
        // reached through `runner()`. Everything below it is untouched.
        //
        // AN IN-PROCESS HARNESS IS SKIPPED, and the fixture is still exactly as strong. What
        // it pins is that the two harnesses which existed before the split still build
        // byte-identical children; a harness added afterwards that spawns nothing has no argv
        // to have changed and could not appear in a capture taken before it existed. Skipping
        // is checked rather than assumed — a spawned harness added later WOULD have to be
        // captured, and would fail the key comparison below until it was.
        let Runner::Spawned(spawned) = harness.runner() else {
            continue;
        };
        let agy = *id == ANTIGRAVITY_ID;
        let (cfg, ambient) = match agy {
            true => (agy_cfg.clone(), agy_model.clone()),
            false => (cfg.clone(), ActiveModel::ambient()),
        };
        let mcp = main_mcp_config(&cfg, spawned);
        let cases: Vec<(&str, TurnRequest<'_>)> = vec![
            (
                "title",
                title_child_request(&cfg, "PROMPT", &ambient, TURN_ID),
            ),
            (
                "diet",
                diet_child_request(&cfg, "PROMPT", &ambient, TURN_ID),
            ),
            (
                "vaultqa",
                vaultqa_child_request(&cfg, "PROMPT", &ambient, TURN_ID),
            ),
            (
                "main-write",
                main_turn_request(
                    &cfg,
                    "PROMPT",
                    None,
                    &ambient,
                    Capability::Write,
                    mcp,
                    TURN_ID,
                ),
            ),
            (
                "main-write-resume",
                main_turn_request(
                    &cfg,
                    "PROMPT",
                    Some(RESUME_SESSION),
                    &ambient,
                    Capability::Write,
                    mcp,
                    TURN_ID,
                ),
            ),
            (
                "main-read",
                main_turn_request(
                    &cfg,
                    "PROMPT",
                    None,
                    &ambient,
                    Capability::Read,
                    mcp,
                    TURN_ID,
                ),
            ),
        ];
        let mut per = serde_json::Map::new();
        for (label, mut req) in cases {
            if agy && req.capability == Capability::Write {
                req.write_lock = Some(&agy_lock);
            }
            let cmd = spawned.build_turn(&cfg, &req).expect("a child");
            let seen = match agy {
                true => capture_antigravity(&cmd, &cfg),
                false => capture(&cmd),
            };
            per.insert(label.to_string(), seen);
        }
        out.insert((*id).to_string(), Value::Object(per));
    }
    Value::Object(out)
}

#[test]
fn every_turn_request_builds_the_same_child_it_did_before_the_trait_split() {
    let now = rows();
    if std::env::var("JESSE_ARGV_FIXTURE_WRITE").is_ok() {
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(fixture_path(), text).expect("write the fixture");
        return;
    }
    let before: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture_path()).expect("the committed pre-split fixture"),
    )
    .expect("the fixture is JSON");

    // Compared per row rather than as one blob, so a failure names the harness and the call
    // site that moved instead of dumping two 600-line documents at the reader.
    let before_map = before.as_object().expect("an object");
    let now_map = now.as_object().expect("an object");
    assert_eq!(
        before_map.keys().collect::<Vec<_>>(),
        now_map.keys().collect::<Vec<_>>(),
        "the set of harnesses changed"
    );
    for (harness, rows) in before_map {
        let rows = rows.as_object().expect("an object");
        let mine = now_map[harness].as_object().expect("an object");
        assert_eq!(
            rows.keys().collect::<Vec<_>>(),
            mine.keys().collect::<Vec<_>>(),
            "{harness}: the set of call sites changed"
        );
        for (site, expected) in rows {
            assert_eq!(
                &mine[site], expected,
                "{harness}/{site}: this child is not the one the pre-split bridge spawned"
            );
        }
    }
}
