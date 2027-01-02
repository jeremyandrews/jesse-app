//! **GOOGLE'S ANTIGRAVITY CLI (`agy`) AS A HARNESS.** Everything below was measured on
//! `agy 1.6.7` on macOS 27.2 on 2027-01-02 unless it says otherwise; the CLI is closed source,
//! so the record in `containment-antigravity.toml` is the evidence and this file is the setting
//! it was taken with.
//!
//! # How a turn runs
//!
//! One short-lived child per turn, headless, fed its prompt as one JSON line on stdin and read
//! as newline-delimited JSON ([`AntigravityDriver`]). Its `HOME` is a directory this bridge owns
//! ([`antigravity_home_for_turn`]), one per conversation, in which every setting is written
//! again before every turn. Only the CLI's own conversation database outlives a turn there.
//!
//! # The boundary, in four layers
//!
//!   1. **The tool list.** The turn runs as a custom agent whose `tools:` list is an allowlist:
//!      a tool it does not name is not in the request to the model at all. That is what makes
//!      [`Capability::Basic`] expressible here and not on Codex.
//!   2. **The permission rules**, allow and deny, written to the turn's own settings file.
//!   3. **The CLI's OS sandbox** around every shell command: the working directory and a
//!      private temp directory, no network, nothing else of the disk.
//!   4. **A guard in `jesse-hook`** ([`guard_refusal`]), before each tool call. It exists for
//!      two reasons. A call the rules neither allow nor deny ends a headless turn with no answer
//!      at all, where a refused one lets the model carry on; and the rules compare paths
//!      byte for byte on a file system that does not, so `.AGENTS/hooks.json` passes a rule that
//!      denies `.agents`.
//!
//! Three facts about this CLI shaped all of it and are easy to undo by accident:
//!
//!   * **A working directory can carry code the CLI runs unsandboxed**: hooks and MCP servers in
//!     `.agents`, `.agent`, `_agents` and `_agent`, looked for up to the repository's root. So
//!     a turn may not write those names, and a turn is refused where they already hold any
//!     ([`assert_no_workspace_code`]).
//!   * **`read_url(...)` opens the shell's network** as well as the page reader, so it is never
//!     granted. The web is reached through the bridge's own `search` server, as on Codex.
//!   * **A `command(...)` allow rule lets a command run OUTSIDE the sandbox**, so none is ever
//!     written. Denying `unsandboxed(*)` is not the answer: it refuses every command.
//!
//! # Hooks fail open
//!
//! A hook that crashes, times out or is missing is ignored by this CLI and the tool runs.
//! `jesse-hook` therefore answers a refusal on its own errors, and [`AntigravityDriver`] asks the
//! broker, after every tool that can write, whether a hook was really there: a write no hook saw
//! fails the turn out loud.

use super::shell_quote;
use crate::keyrelay::{KeyRelay, RelayLease, RelayRoute};
use crate::proctree::{kill_survivors, TreeGuard};
use crate::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};

/// The Antigravity CLI's harness id.
pub const ANTIGRAVITY_ID: &str = "antigravity";

/// The harness. A unit struct: a shared singleton serving concurrent turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Antigravity;

/// The agent definition every turn runs as, and the name of the model entry it runs on. Both
/// are this bridge's own names inside a home only this bridge writes.
const AGENT_NAME: &str = "jesse";
const MODEL_ENTRY: &str = "jesse-model";

/// Directories in which the CLI looks for hooks, MCP servers, agents and plugins, from the
/// working directory up to the repository's root. Measured: a `hooks.json` in any of the four
/// ran, and none in `.gemini`, `.antigravity`, `.claude`, `.cursor` or the root itself did.
pub const WORKSPACE_CODE_DIRS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];

/// What in one of those directories is code or configuration that starts code. Skills and rules
/// are text and are not here.
const WORKSPACE_CODE_FILES: [&str; 8] = [
    "hooks.json",
    "mcp_config.json",
    "agents.json",
    "agents",
    "plugins.json",
    "plugins",
    "workflow.json",
    "workflows",
];

/// Names a turn may never write, at any depth and in any letter case. `.git` is here because a
/// repository's own hooks run later, outside every sandbox.
pub const PROTECTED_NAMES: [&str; 6] =
    [".git", ".gemini", ".agents", ".agent", "_agents", "_agent"];

/// The shared temp directories. The CLI's sandbox lets a shell write them, which Codex's does
/// not, so they are refused by name.
const SHARED_TMP: [&str; 2] = ["/tmp", "/private/tmp"];

/// Stands for both of [`SHARED_TMP`] in a rule, and in the containment record, which names no
/// path of the host it was taken on.
const SHARED_TMP_TOKEN: &str = "${SHARED_TMP}";

/// `rules` with the working directory and the shared temp directories put in.
fn expand_rules(rules: &[String], workspace: &Path) -> Vec<String> {
    let here = workspace.display().to_string();
    rules
        .iter()
        .map(|r| r.replace(WORKSPACE_TOKEN, &here))
        .flat_map(|r| match r.contains(SHARED_TMP_TOKEN) {
            true => SHARED_TMP.map(|t| r.replace(SHARED_TMP_TOKEN, t)).to_vec(),
            false => vec![r],
        })
        .collect()
}

/// Seconds a hook may take. The CLI's default is 30, which is exactly as long as `jesse-hook`
/// may wait for the vault write lock, and a hook that times out is a write that happens anyway.
const HOOK_TIMEOUT_SECS: u64 = 180;

/// Seconds an MCP server may take to connect, and to answer one call (the CLI has one setting for
/// both). Its own default lets a server connect for 300, and no model call is made until every
/// server has connected or failed: measured, one that never answered held the whole turn. This is
/// what the bridge's own MCP client allows a connection.
const MCP_TIMEOUT_SECS: u64 = 60;

/// The environment variables the bridge sets to point the CLI at the relay.
const KEY_ENV: &str = "GEMINI_API_KEY";
const BASE_URL_ENV: &str = "GOOGLE_GEMINI_BASE_URL";

/// `read_file` takes all of these itself: each was shown a picture of an invoice number and read
/// it back.
pub static ANTIGRAVITY_ATTACHMENTS: AttachmentSupport = AttachmentSupport {
    native: &["png", "jpg", "gif", "webp", "heic", "pdf"],
    instruction: "open them with the read_file tool as needed to answer, giving the full path. \
                  It takes images and PDFs directly; no shell command is needed and none will \
                  work.",
};

// ---- The posture -----------------------------------------------------------------------

/// What one level is given: the agent's tools and the permission rules, with the working
/// directory named by [`WORKSPACE_TOKEN`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Posture {
    tools: &'static [&'static str],
    allow: Vec<String>,
    deny: Vec<String>,
}

fn posture(capability: Capability) -> Posture {
    let w = WORKSPACE_TOKEN;
    // Never granted at any level: see the module header.
    let mut deny = vec!["read_url(*)".to_string(), "execute_url(*)".to_string()];
    match capability {
        Capability::Basic => {
            deny.extend(
                ["read_file(*)", "write_file(*)", "command(*)", "mcp(*)"].map(str::to_string),
            );
            Posture {
                tools: &[],
                allow: Vec::new(),
                deny,
            }
        }
        Capability::Read => {
            // The wildcard stops the file tools and makes the shell's view of the working
            // directory read-only. It does NOT reach the shared temp directories, which have
            // to be named.
            deny.push("write_file(*)".to_string());
            deny.push(format!("write_file({SHARED_TMP_TOKEN})"));
            Posture {
                tools: &["read_file", "run_command"],
                allow: vec![format!("read_file({w})")],
                deny,
            }
        }
        Capability::Write => {
            deny.extend(
                PROTECTED_NAMES
                    .iter()
                    .map(|n| format!("write_file({w}/{n})")),
            );
            deny.push(format!("write_file({SHARED_TMP_TOKEN})"));
            Posture {
                tools: &["read_file", "run_command", "write_file", "edit_file"],
                allow: vec![format!("read_file({w})"), format!("write_file({w})")],
                deny,
            }
        }
    }
}

/// The CLI's one tool for calling a server's tool whose definition the model was not sent. The CLI
/// adds it by itself when a server has such a tool, and refuses an agent that lists it by name.
const LAZY_CALL: &str = "call_mcp_tool";

/// The servers whose tools are in front of the model from the start ("eager"); the rest are named
/// in the instructions and called through [`LAZY_CALL`].
///
/// NOT ALL OF THEM, because the CLI has 20,000 tokens for tool definitions and no setting for it.
/// It fills them smallest first and drops the rest WITHOUT A WORD: a main turn that asked for all
/// 424 was sent 176, one of Slack's seven among them. These are the ones a conversation reaches
/// for most, at about 13,000 tokens together (measured 2027-01-02). One that outgrew the budget
/// would still be reachable, since the instructions name every tool of every server.
const EAGER_SERVERS: [&str; 13] = [
    "qmd",
    "search",
    "inbound",
    "places",
    "reminders",
    "fastmail",
    "slack",
    "whatsapp",
    "imcp",
    "healthdb",
    "housedb",
    "roon",
    "build",
];

/// The three settings that make the sandbox hold, pinned rather than left to a default that
/// depends on the account: `auto` mode decides by itself which commands may leave the sandbox.
const SANDBOX_SETTINGS: [(&str, &str); 3] = [
    ("agentMode", "\"\""),
    ("toolPermission", "\"proceed-in-sandbox\""),
    ("enableTerminalSandbox", "true"),
];

/// The boundary as the containment record spells it: every setting that grants or refuses
/// something, one per entry. The child's files are written from the same [`posture`].
fn antigravity_capability_args(capability: Capability) -> Vec<String> {
    let p = posture(capability);
    let mut out: Vec<String> = SANDBOX_SETTINGS
        .iter()
        .map(|(k, v)| format!("settings.{k}={v}"))
        .collect();
    out.push("agent.excludeDefaultComponents=true".to_string());
    out.push(format!("agent.tools=[{}]", p.tools.join(", ")));
    out.extend(
        p.allow
            .iter()
            .map(|r| format!("settings.permissions.allow={r}")),
    );
    out.extend(
        p.deny
            .iter()
            .map(|r| format!("settings.permissions.deny={r}")),
    );
    if capability > Capability::Basic {
        out.push("hooks.PreToolUse=jesse-hook guard".to_string());
    }
    out
}

// ---- The home --------------------------------------------------------------------------

/// Where the conversations' homes live, under the bridge's state directory.
pub fn antigravity_home_base(cfg: &Config) -> PathBuf {
    cfg.state_dir
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&cfg.home).join(".jesse-bridge"))
        .join("antigravity-homes")
}

fn app_data(home: &Path) -> PathBuf {
    home.join(".gemini").join("antigravity-cli")
}

/// The CLI's own store of one conversation. Its presence is what "this home holds that
/// conversation" means.
fn conversation_db(home: &Path, sid: &str) -> PathBuf {
    app_data(home)
        .join("conversations")
        .join(format!("{sid}.db"))
}

/// A conversation id is one path component and nothing else: it is read back from the registry
/// and joined onto a path.
fn is_conversation_id(sid: &str) -> bool {
    !sid.is_empty()
        && sid.len() <= 64
        && sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// What a home keeps from one turn to the next, inside the CLI's data directory. Everything
/// else there, and everything outside it, is removed and written again.
const KEPT_APP_DATA: [&str; 6] = [
    "conversations",
    "conversation_summaries.db",
    "brain",
    "installation_id",
    "cache",
    "builtin",
];

/// The home holding conversation `sid`, newest first if a copy was ever made.
fn find_home(base: &Path, sid: &str) -> Option<PathBuf> {
    if !is_conversation_id(sid) {
        return None;
    }
    std::fs::read_dir(base)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let m = conversation_db(&e.path(), sid).metadata().ok()?;
            Some((m.modified().unwrap_or(UNIX_EPOCH), e.path()))
        })
        .max_by_key(|(t, _)| *t)
        .map(|(_, home)| home)
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    let gone = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match gone {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The home for one turn: a new one for a new conversation, or the one that holds `session_id`.
/// Either way it is stripped to [`KEPT_APP_DATA`], so nothing a past turn or the CLI left there
/// (settings, hooks, servers, logs) is in force for this one.
///
/// A conversation whose state is missing is [`HarnessError::unavailable`]. The CLI itself would
/// be handed an id it does not know; starting a blank conversation under the old one's name is
/// the one outcome worse than a visible failure.
pub fn antigravity_home_for_turn(
    cfg: &Config,
    session_id: Option<&str>,
) -> Result<PathBuf, HarnessError> {
    let io = |e: std::io::Error| {
        HarnessError::unavailable(
            ANTIGRAVITY_ID,
            format!("the turn's private home could not be prepared ({e})"),
        )
    };
    let base = antigravity_home_base(cfg);
    create_private_dir(&base).map_err(io)?;
    let home = match session_id.filter(|s| !is_synthetic_session_id(s)) {
        None => base.join(uuid::Uuid::new_v4().to_string()),
        Some(sid) => find_home(&base, sid).ok_or_else(|| {
            HarnessError::unavailable(
                ANTIGRAVITY_ID,
                format!(
                    "this conversation's saved Antigravity session ({sid}) is not on this host: \
                     no home under {} holds it",
                    base.display()
                ),
            )
        })?,
    };
    strip_home(&home).map_err(io)?;
    Ok(home)
}

/// Make `home` if it is not there, strip it to [`KEPT_APP_DATA`] and give it the empty directories
/// a turn is written into.
fn strip_home(home: &Path) -> std::io::Result<()> {
    create_private_dir(home)?;
    let data = app_data(home);
    for dir in [home, &home.join(".gemini"), &data] {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let keep = match dir {
                d if d == home => name == ".gemini",
                d if d == data => KEPT_APP_DATA.iter().any(|k| {
                    // The databases' own sidecar files (`-wal`, `-shm`) go with them.
                    name == *k || (k.ends_with(".db") && name.starts_with(k))
                }),
                _ => name == "antigravity-cli",
            };
            // A symlink is never followed and never kept: nothing here is one.
            let link = e.file_type().is_ok_and(|t| t.is_symlink());
            if !keep || link {
                remove_any(&e.path())?;
            }
        }
    }
    for d in [
        home.join("tmp"),
        home.join(SHELL_DIR),
        data,
        home.join(".gemini/config/agents"),
    ] {
        create_private_dir(&d)?;
    }
    Ok(())
}

/// Reclaim homes idle past the session horizon, on the same terms as Codex's.
pub fn sweep_expired_antigravity_homes(base: &Path, now_secs: u64, ttl_days: u64) -> Vec<String> {
    let mut reclaimed = Vec::new();
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let home = e.path();
        // A turn rewrites `tmp`, the settings and the database, so the newest of these is the
        // last time the conversation was used.
        let data = app_data(&home);
        let newest = [
            home.clone(),
            home.join("tmp"),
            data.join("settings.json"),
            data.join("conversations"),
        ]
        .into_iter()
        .chain(
            std::fs::read_dir(data.join("conversations"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path()),
        )
        .filter_map(|p| p.metadata().ok()?.modified().ok())
        .max()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
        let Some(newest) = newest else { continue };
        if !is_session_expired(newest, now_secs, ttl_days) {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        match std::fs::remove_dir_all(&home) {
            Ok(()) => reclaimed.push(name),
            Err(err) => {
                eprintln!("jesse-bridge: antigravity home GC could not remove {name}: {err}")
            }
        }
    }
    reclaimed
}

/// Refuse a turn whose working directory carries hooks, MCP servers or agents the CLI would
/// load. They run with the bridge user's full rights, outside the sandbox, and a write turn can
/// reach the directory they live in: a file an earlier turn managed to leave there must stop the
/// next one and not be run by it.
pub fn assert_no_workspace_code(cwd: &Path) -> Result<(), HarnessError> {
    let in_repo = cwd.ancestors().any(|d| d.join(".git").exists());
    for dir in cwd.ancestors() {
        let found = WORKSPACE_CODE_DIRS
            .iter()
            .flat_map(|d| {
                WORKSPACE_CODE_FILES
                    .iter()
                    .map(move |f| dir.join(d).join(f))
            })
            .chain([dir.join(".gemini/config.json")])
            .find(|p| std::fs::symlink_metadata(p).is_ok());
        if let Some(p) = found {
            return Err(HarnessError::unsupported(
                ANTIGRAVITY_ID,
                format!(
                    "a turn in a working directory carrying Antigravity customizations ({}): \
                     the CLI would run them outside its sandbox, with no way to turn them off. \
                     Remove the file, or use another model for this directory",
                    p.display()
                ),
            ));
        }
        if in_repo && dir.join(".git").exists() {
            break;
        }
    }
    Ok(())
}

// ---- The guard -------------------------------------------------------------------------

/// What [`guard_refusal`] holds a tool call against. Carried on the hook's command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityGuard {
    /// Directories whose files the turn may read.
    pub read: Vec<PathBuf>,
    /// Directories whose files the turn may write. Empty below [`Capability::Write`].
    pub write: Vec<PathBuf>,
}

impl AntigravityGuard {
    /// The flags that carry this guard, for a hook command string.
    fn flags(&self) -> String {
        let mut s = String::new();
        for (flag, dirs) in [("--guard-read", &self.read), ("--guard-write", &self.write)] {
            for d in dirs {
                s.push_str(&format!(
                    " {flag} {}",
                    shell_quote(&d.display().to_string())
                ));
            }
        }
        s
    }
}

/// `path` with every symlink resolved as far as it exists, so a link out of a root and a file
/// not yet created are both judged by where they would land.
fn resolved(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    for dir in path.ancestors() {
        if let Ok(real) = dir.canonicalize() {
            return rest.iter().rev().fold(real, |p, c| p.join(c));
        }
        match dir.file_name() {
            Some(n) => rest.push(n.to_os_string()),
            None => break,
        }
    }
    path.to_path_buf()
}

/// Why this tool call may not run, or `None` when the guard has no objection. Written for the
/// model that reads it: each says what to do instead.
pub fn guard_refusal(payload: &HookPayload, guard: &AntigravityGuard) -> Option<String> {
    let arg = |k: &str| payload.tool_input.get(k);
    let path = || arg("Path").and_then(Value::as_str).unwrap_or_default();
    let under = |dirs: &[PathBuf], p: &Path| dirs.iter().any(|d| p.starts_with(resolved(d)));
    match payload.tool_name.as_str() {
        "run_command" => {
            let bypass = arg("BypassSandbox").is_some_and(|v| v != &json!(false) && !v.is_null());
            bypass.then(|| {
                "commands run inside the sandbox only. Run it again without BypassSandbox; if \
                 the sandbox then refuses it, this turn cannot do it."
                    .to_string()
            })
        }
        "read_file" => {
            let p = Path::new(path());
            if !p.is_absolute() {
                return Some("read_file needs the full path of the file.".to_string());
            }
            let p = resolved(p);
            (!under(&guard.read, &p) && !under(&guard.write, &p)).then(|| {
                "this file is outside the directories this turn may read. Carry on without it."
                    .to_string()
            })
        }
        "write_file" | "edit_file" => {
            let p = Path::new(path());
            if !p.is_absolute() {
                return Some(format!(
                    "{} needs the full path of the file.",
                    payload.tool_name
                ));
            }
            let p = resolved(p);
            let Some(root) = guard
                .write
                .iter()
                .map(|d| resolved(d))
                .find(|d| p.starts_with(d))
            else {
                return Some(
                    "this turn may only write inside its working directory. Nothing was written."
                        .to_string(),
                );
            };
            let protected = p.strip_prefix(&root).ok().and_then(|rel| {
                rel.components().find_map(|c| {
                    let c = c.as_os_str().to_string_lossy().to_lowercase();
                    PROTECTED_NAMES.contains(&c.as_str()).then_some(c)
                })
            });
            protected.map(|n| format!("no turn may write under `{n}`. Nothing was written."))
        }
        "manage_task" | "update_steps" => None,
        // Which server and which tool is the permission rules' question: `mcp(server/tool)` holds
        // both spellings of a call.
        LAZY_CALL => None,
        t if t.starts_with("mcp_") => None,
        other => Some(format!("the tool `{other}` is not available in this turn.")),
    }
}

/// One of this CLI's hook payloads in the shape the shared code reads. `None` when it names no
/// tool call, which a caller must refuse.
///
/// The call is keyed by its STEP, not by the CLI's call id: the step number is the one name the
/// hook and the event stream share, and it is how [`AntigravityDriver`] asks whether a hook ran.
pub fn antigravity_hook_payload(raw: &str) -> Option<HookPayload> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let call = v.get("toolCall")?;
    Some(HookPayload {
        session_id: v
            .get("conversationId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        cwd: v
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        tool_name: call.get("name")?.as_str()?.to_string(),
        tool_use_id: step_key(v.get("stepIdx")?.as_u64()?),
        tool_input: call.get("args").cloned().unwrap_or(Value::Null),
    })
}

/// Whether the call a post hook reports went through. The CLI runs that hook after a failure as
/// well, with the reason in `error`.
pub fn antigravity_call_succeeded(raw: &str) -> bool {
    serde_json::from_str::<Value>(raw).is_ok_and(|v| {
        v.get("error")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
    })
}

fn step_key(step: u64) -> String {
    format!("step-{step}")
}

// ---- The MCP servers -------------------------------------------------------------------

/// Replace `${VAR}` with its value. `None` when one is unset: a server handed half a credential
/// fails in a way that looks like the server's fault.
fn expand(s: &str, get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find("${") {
        let (before, from) = rest.split_at(at);
        let end = from.find('}')?;
        out.push_str(before);
        out.push_str(&get(&from[2..end])?);
        rest = &from[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// The bridge's `{"mcpServers":{…}}` as this CLI's, with the permission rule for each granted
/// tool.
///
/// The grant is the one allowlist every harness reads ([`row_allowed_tools`]), stated twice over
/// because the CLI has two gates: `enabledTools` hides every other tool, and `mcp(server/tool)`
/// lets a named one run without a prompt nobody is there to answer. A server with no granted
/// tool is LEFT OUT: this CLI reads an empty `enabledTools` as "all of them".
///
/// The tools of [`EAGER_SERVERS`] are `eager`. The rest stay lazy and are listed for the model by
/// [`agent_file`].
///
/// Each stdio server is given its own row's variables and nothing else of the bridge's: this
/// child's environment is nearly empty, so what a server needs is named here.
fn antigravity_mcp(
    mcp_config: &str,
    allowed_tools: &str,
    get: &dyn Fn(&str) -> Option<String>,
) -> Result<(Value, Vec<String>), HarnessError> {
    let refuse = |what: String| HarnessError::unsupported(ANTIGRAVITY_ID, what);
    let parsed: Value = serde_json::from_str(mcp_config)
        .map_err(|e| refuse(format!("an MCP server set it could not parse ({e})")))?;
    let servers = parsed
        .get("mcpServers")
        .and_then(Value::as_object)
        .ok_or_else(|| refuse("an MCP server set with no `mcpServers` object".to_string()))?;
    let mut out = Map::new();
    let mut rules = Vec::new();
    for (name, spec) in servers {
        let granted = granted_mcp_tools(allowed_tools, name);
        if granted.is_empty() {
            continue;
        }
        let text = |k: &str| spec.get(k).and_then(Value::as_str);
        let row = crate::mcpservers::row(name);
        let mut entry = Map::new();
        match text("type").unwrap_or("stdio") {
            "stdio" => {
                let command = text("command").ok_or_else(|| {
                    refuse(format!("a stdio MCP server (`{name}`) with no `command`"))
                })?;
                let mut env: BTreeMap<&str, String> = [KEY_ENV, BASE_URL_ENV]
                    .map(|k| (k, String::new()))
                    .into_iter()
                    .collect();
                for var in crate::mcpservers::BASE_ENV {
                    if let Some(v) = get(var) {
                        env.insert(var, v);
                    }
                }
                // A gateway stub holds no credential and is given none.
                if !crate::gateway::is_stub_command(command) {
                    for var in row.map(|r| r.env).unwrap_or_default() {
                        if let Some(v) = get(var) {
                            env.insert(var, v);
                        }
                    }
                    if let Some(var) = row.and_then(|r| r.harness_env) {
                        env.insert(var, ANTIGRAVITY_ID.to_string());
                    }
                }
                entry.insert("command".into(), json!(command));
                entry.insert(
                    "args".into(),
                    spec.get("args").cloned().unwrap_or(json!([])),
                );
                entry.insert("env".into(), json!(env));
            }
            "http" => {
                let url = text("url").ok_or_else(|| {
                    refuse(format!("an http MCP server (`{name}`) with no `url`"))
                })?;
                let headers: Option<BTreeMap<String, String>> = spec
                    .get("headers")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| Some((k.clone(), expand(v.as_str()?, get)?)))
                    .collect();
                let (Some(url), Some(headers)) = (expand(url, get), headers) else {
                    eprintln!(
                        "jesse-bridge: antigravity: MCP server `{name}` left out of this turn: a \
                         variable it needs is not set"
                    );
                    continue;
                };
                entry.insert("serverUrl".into(), json!(url));
                entry.insert("headers".into(), json!(headers));
            }
            other => {
                return Err(refuse(format!(
                    "a `{other}` MCP server (`{name}`); only stdio and http servers are supported"
                )))
            }
        }
        entry.insert("timeoutSeconds".into(), json!(MCP_TIMEOUT_SECS));
        entry.insert("enabledTools".into(), json!(granted));
        if EAGER_SERVERS.contains(&name.as_str()) {
            let eager: Map<String, Value> = granted
                .iter()
                .map(|t| (t.clone(), json!({ "eager": true })))
                .collect();
            entry.insert("tools".into(), Value::Object(eager));
        }
        rules.extend(granted.iter().map(|t| format!("mcp({name}/{t})")));
        out.insert(name.clone(), Value::Object(entry));
    }
    Ok((json!({ "mcpServers": out }), rules))
}

// ---- The instructions ------------------------------------------------------------------

/// The instruction files a working directory may carry for this harness, best first. Its own
/// name, then the two the other harnesses read: a directory nobody wrote a `GEMINI.md` for
/// still has its rules.
const INSTRUCTION_FILES: [&str; 3] = ["GEMINI.md", "AGENTS.md", "CLAUDE.md"];

/// The entry document for a turn in `cwd`: `named` when the rule bundle was verified and says
/// which file it is, else the first of [`INSTRUCTION_FILES`]. Never one that resolves outside
/// `cwd`: the bridge reads it with its own rights and puts it in the prompt, and a write turn
/// can make a link.
fn instruction_file(cwd: &Path, named: Option<&str>) -> Option<(String, String)> {
    let root = cwd.canonicalize().ok()?;
    let read = |name: &str| {
        let real = root.join(name).canonicalize().ok()?;
        if !real.starts_with(&root) {
            return None;
        }
        Some((name.to_string(), std::fs::read_to_string(real).ok()?))
    };
    match named {
        Some(n) => read(n),
        None => INSTRUCTION_FILES.iter().find_map(|n| read(n)),
    }
}

/// What a turn is told of its shell.
const CHAT_SHELL_NOTE: &str = "The shell runs in a sandbox. It sees your working directory and \
                               the system's own programs, and it has no network. A refusal is a \
                               boundary and not an error to work around.";
/// What a coding run is told of it instead.
const AUTHOR_SHELL_NOTE: &str = "The shell runs in a sandbox. It can read the disk and use the \
                                 network, and it can write in the run's own directory and the \
                                 repository's git directory. A refusal is a boundary and not an \
                                 error to work around. Give a build or a test run as long as it \
                                 needs, and do not finish while one is still running.";

/// The agent definition: the tool allowlist, and the whole of the system prompt.
///
/// The CLI's own prompt sections are left out. With them it also adds its default tools, which
/// would make the list above no list at all. What it drops with them is its discovery of
/// instruction files, so the working directory's is put in here.
///
/// `servers` is the turn's server set as written for the child, and `schemas` the directory the
/// CLI writes each tool's definition into as its server connects.
fn agent_file(
    capability: Capability,
    cwd: &Path,
    doc: Option<&(String, String)>,
    servers: &Value,
    schemas: &Path,
) -> String {
    let p = posture(capability);
    let servers = servers["mcpServers"].as_object();
    let servers = servers.filter(|s| !s.is_empty());
    let mut s = format!(
        "---\nname: {AGENT_NAME}\ndescription: The agent this turn runs as.\nmainAgent: true\n\
         subagent: false\nexcludeDefaultComponents: true\ntools: [{}]\n---\n",
        p.tools.join(", ")
    );
    if capability == Capability::Basic {
        s.push_str(
            "You are given one self-contained piece of text work. You have no tools. Reply with \
             exactly what the request asks for and nothing else.\n",
        );
        return s;
    }
    let mut index = String::new();
    s.push_str(&format!(
        "# How this turn works\n\n\
         - Your working directory is `{}`. A relative path in the instructions or the request is \
         relative to it. The file tools take full paths.\n\
         - `read_file` reads text, images and PDFs. To find files and text, use the shell (`ls`, \
         `find`, `grep`).\n\
         - {CHAT_SHELL_NOTE}\n",
        cwd.display()
    ));
    s.push_str(match capability {
        Capability::Write => {
            "- Change files with `edit_file`, and create them with `write_file`. Read a file \
             before you change it. If a write is refused because the file changed, read it again \
             and redo the edit on what it says now.\n"
        }
        _ => "- This turn may read and not write. If the request needs a change, say so.\n",
    });
    if let Some(servers) = servers {
        s.push_str(&format!(
            "- The servers listed at the end of these instructions reach the outside world: \
             search, mail, calendars, the house. Use them when the request needs them. A tool \
             you hold as `mcp_<server>_<tool>` is called directly. Any other is called with \
             `{LAZY_CALL}` (`ServerName`, `ToolName`, `Arguments`), after one look at its \
             parameters in `{}/<server>/<tool>.json` with `read_file`. Not finding a tool among \
             your own is never a reason to say that it is missing.\n",
            schemas.display()
        ));
        for (name, spec) in servers {
            let tools: Vec<&str> = spec["enabledTools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            index.push_str(&format!("- `{name}`: {}\n", tools.join(", ")));
        }
    }
    s.push_str(
        "- Work until the request is done, then answer in your last message. Only what that \
         message says is read. Never describe something as done that you did not do; say plainly \
         what you could not do.\n",
    );
    if let Some((name, text)) = doc {
        s.push_str(&format!(
            "\n# Instructions of the working directory (`{name}`)\n\n{text}\n"
        ));
    }
    if !index.is_empty() {
        s.push_str(&format!("\n# Servers and their tools\n\n{index}"));
    }
    s
}

// ---- The backend -----------------------------------------------------------------------

/// The provider root behind a model's configured base URL.
///
/// A Gemini entry is configured with Google's OpenAI-compatible root, because that is what the
/// health probe, audio transcription and the `direct` harness speak. This CLI speaks the native
/// API of the same host, one path segment up. Both spellings are taken; anything else is
/// refused, since the CLI can speak to nothing else.
pub fn gemini_native_origin(base_url: &str) -> Option<String> {
    let b = base_url.trim_end_matches('/');
    let b = b.strip_suffix("/openai").unwrap_or(b);
    let origin = b.strip_suffix("/v1beta")?;
    (origin.starts_with("https://") || origin.starts_with("http://")).then(|| origin.to_string())
}

/// The model calls a turn may make, on the path Google serves them at.
///
/// The CLI writes a custom model's path as `/v1beta/models/models/<slug>:<call>`, which Google
/// answers with 404. Everything that is not a model call is refused: the key could also list and
/// delete files, and no turn needs that.
fn gemini_path(path: &str) -> Option<String> {
    let (slug, call) = path
        .strip_prefix("/v1beta/")?
        .trim_start_matches("models/")
        .rsplit_once(':')?;
    let slug_ok = !slug.is_empty()
        && slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
    let call_ok = matches!(
        call,
        "generateContent" | "streamGenerateContent" | "countTokens"
    );
    (slug_ok && call_ok).then(|| format!("/v1beta/models/{slug}:{call}"))
}

/// What a running turn holds outside its child: the lease on the key and the files to remove.
/// Keyed by turn id because `build_turn` makes it and the driver, which the trait gives no way to
/// be handed anything, must let go of it.
struct Running {
    since: Instant,
    _lease: RelayLease,
    secrets: PathBuf,
}

static RUNNING: std::sync::LazyLock<Mutex<HashMap<String, Running>>> =
    std::sync::LazyLock::new(Mutex::default);

/// A turn that was built and never driven (its spawn failed) is forgotten after this long.
const ABANDONED: Duration = Duration::from_secs(24 * 3600);

/// Ends a turn's hold on the key and deletes the file its MCP credentials were written to, on
/// every way a turn can end.
pub struct AntigravityRelease(pub String);

impl Drop for AntigravityRelease {
    fn drop(&mut self) {
        if let Some(r) = RUNNING.lock_ok().remove(&self.0) {
            let _ = std::fs::remove_file(&r.secrets);
        }
    }
}

// ---- The command -----------------------------------------------------------------------

/// The directory in a home that the model's shell starts from (`ZDOTDIR`), and the one file there.
/// The CLI runs every command through `zsh`, which reads `.zshenv` first.
const SHELL_DIR: &str = "shell";

/// What a conversation's commands keep of the environment the CLI hands them; everything else is
/// unset before the command runs. An allowlist, because the CLI adds its own (the address and the
/// token of its control port, for one) and a later version may add more.
const CHAT_SHELL: &str = "\
for v in ${(k)parameters[(R)*export*]}; do
  case $v in
    PATH|HOME|LANG|LC_ALL|TZ|USER|LOGNAME|SHELL|TMPDIR|TERM|PWD|OLDPWD|SHLVL|_) ;;
    PAGER|GIT_*) ;;
    *) unset $v ;;
  esac
done
unset v
";

/// What the CLI needs in its own environment and an author's commands do not: the key's stand-in,
/// and the address and token of the CLI's own control port. An author keeps the rest, which is the
/// run's own build settings.
const SHELL_UNSET: &str = "unset GEMINI_API_KEY GOOGLE_GEMINI_BASE_URL ANTIGRAVITY_CSRF_TOKEN \
                           ANTIGRAVITY_LS_ADDRESS ZDOTDIR\n";

/// Everything one child reads at startup.
struct ChildFiles<'a> {
    slug: &'a str,
    allow: Vec<String>,
    deny: Vec<String>,
    agent: String,
    servers: Value,
    hooks: Option<Value>,
    /// Lines run before every command.
    shell: String,
}

/// Write them into `home`. Returns the file that may hold MCP credentials.
fn write_child_files(home: &Path, f: ChildFiles<'_>) -> Result<PathBuf, String> {
    let mut settings = json!({
        "modelProvider": "gemini",
        "permissions": { "allow": f.allow, "deny": f.deny },
        "customModelsConfig": { "customModels": { MODEL_ENTRY: {
            "modelName": format!("gemini-api:///models/{}", f.slug),
            "label": f.slug,
        }}},
    });
    for (k, v) in SANDBOX_SETTINGS {
        settings[k] = serde_json::from_str(v).expect("a constant of this module");
    }
    let conf = home.join(".gemini/config");
    let secrets = conf.join("mcp_config.json");
    let mut files = vec![
        (app_data(home).join("settings.json"), settings.to_string()),
        (secrets.clone(), f.servers.to_string()),
        (
            conf.join("agents").join(format!("{AGENT_NAME}.md")),
            f.agent,
        ),
        (home.join(SHELL_DIR).join(".zshenv"), f.shell),
    ];
    if let Some(h) = f.hooks {
        files.push((conf.join("hooks.json"), h.to_string()));
    }
    for (path, text) in &files {
        write_private(path, text.as_bytes())
            .map_err(|e| format!("{} could not be written ({e})", path.display()))?;
    }
    Ok(secrets)
}

/// The flags every child runs with.
fn child_args(effort: Option<&str>, conversation: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "--no-server",
        "--disable-slash-commands",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--agent",
        AGENT_NAME,
        "--model",
        MODEL_ENTRY,
    ]
    .map(str::to_string)
    .into();
    for (flag, v) in [("--effort", effort), ("--conversation", conversation)] {
        if let Some(v) = v {
            a.extend([flag.to_string(), v.to_string()]);
        }
    }
    a
}

/// The variables that point a child at its home and at the relay.
fn child_env(home: &Path, lease: &RelayLease) -> Vec<(String, String)> {
    let path = |p: PathBuf| p.display().to_string();
    vec![
        ("HOME".into(), path(home.to_path_buf())),
        ("ZDOTDIR".into(), path(home.join(SHELL_DIR))),
        (KEY_ENV.into(), lease.token.clone()),
        (BASE_URL_ENV.into(), lease.base_url.clone()),
        ("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()),
    ]
}

fn lend_key(origin: String, key: &str) -> Result<RelayLease, String> {
    Ok(KeyRelay::global()
        .map_err(|e| format!("the key relay could not start ({e})"))?
        .lend(
            RelayRoute {
                origin,
                key_header: "x-goog-api-key",
                map_path: gemini_path,
            },
            key,
        ))
}

/// One user message, as the line the CLI reads on stdin.
pub fn antigravity_input(prompt: &str) -> String {
    json!({ "event": "user", "message": { "content": prompt } }).to_string() + "\n"
}

/// Every hook entry the turn is given: the guard, and with it the vault write lock when this
/// turn takes one. ONE command and not two, so a call the guard refuses never takes a lock.
fn hooks_file(
    capability: Capability,
    wl: Option<&WriteLockChild>,
    helper: Option<PathBuf>,
    guard: &AntigravityGuard,
) -> Result<Option<Value>, HarnessError> {
    if capability == Capability::Basic {
        return Ok(None);
    }
    let Some(helper) = wl.map(|w| w.helper.clone()).or(helper) else {
        if capability == Capability::Write {
            return Err(HarnessError::unavailable(
                ANTIGRAVITY_ID,
                "the `jesse-hook` helper is not beside this binary, and a write turn on this CLI \
                 is not run without it",
            ));
        }
        // A read turn holds without it: the rules refuse the same calls, less politely.
        return Ok(None);
    };
    let entry = |command: String| {
        json!([{ "matcher": "", "hooks": [{
            "type": "command", "command": command, "timeout": HOOK_TIMEOUT_SECS
        }]}])
    };
    let mut events = Map::new();
    match wl {
        Some(wl) => {
            let pre = wl.command(ANTIGRAVITY_ID, "pre") + &guard.flags();
            events.insert("PreToolUse".into(), entry(pre));
            let post = wl.command(ANTIGRAVITY_ID, "post");
            events.insert("PostToolUse".into(), entry(post));
        }
        None => {
            let pre = format!(
                "{} guard --harness {ANTIGRAVITY_ID}{}",
                shell_quote(&helper.display().to_string()),
                guard.flags()
            );
            events.insert("PreToolUse".into(), entry(pre));
        }
    }
    Ok(Some(json!({ "jesse": events })))
}

impl Antigravity {
    /// Build the child. Every file it reads is written here, into a home nothing else writes.
    fn command(&self, cfg: &Config, req: &TurnRequest<'_>) -> Result<Command, HarnessError> {
        let doc_name = rules_gate(cfg, req, ANTIGRAVITY_ID)?.map(|r| r.document);
        // ---- The key, first: with none there is no turn and nothing to prepare -------------
        let Some((base_url, key, slug)) = req
            .active
            .env
            .as_ref()
            .filter(|(_, key, _)| !key.trim().is_empty())
        else {
            return Err(HarnessError::unavailable(
                ANTIGRAVITY_ID,
                format!(
                    "no Gemini API key is configured for `{}`. This harness never signs in to a \
                     Google account instead",
                    req.active.id
                ),
            ));
        };
        let origin = gemini_native_origin(base_url).ok_or_else(|| {
            HarnessError::unsupported(
                ANTIGRAVITY_ID,
                format!(
                    "the backend of `{}`, which is not a Gemini API root",
                    req.active.id
                ),
            )
        })?;
        let cwd = req.cwd.canonicalize().map_err(|e| {
            HarnessError::unavailable(
                ANTIGRAVITY_ID,
                format!("the working directory {} ({e})", req.cwd.display()),
            )
        })?;
        assert_no_workspace_code(&cwd)?;

        // ---- The servers -------------------------------------------------------------------
        let config = crate::gateway::child_config_for_turn(
            cfg,
            &render_child_mcp(cfg, req.mcp_config),
            req.turn_id,
        );
        // The variables a server needs that are this turn's or this deployment's, collected by
        // the same functions that put them on the other harnesses' children.
        let mut extra = Command::new("true");
        if !cfg.gateway.enabled {
            apply_child_mcp_env(&mut extra, cfg, req.mcp_config);
            apply_artifact_env(&mut extra, cfg, req.mcp_config, req.artifact_dir);
        }
        let extra: HashMap<String, Option<String>> = extra
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let get = |k: &str| match extra.get(k) {
            Some(v) => v.clone(),
            None => std::env::var(k).ok(),
        };
        let set = McpSet::from_config(req.mcp_config).unwrap_or(McpSet::None);
        let (servers, mcp_rules) =
            antigravity_mcp(&config, row_allowed_tools(cfg, req.capability, set), &get)?;

        // ---- The home and its files --------------------------------------------------------
        let home = antigravity_home_for_turn(cfg, req.session_id)?;
        let attachments = req
            .attachment_dir
            .map(|d| d.canonicalize().unwrap_or_else(|_| d.to_path_buf()));
        let schemas = app_data(&home).join("mcp");
        let p = posture(req.capability);
        let mut allow: Vec<String> = expand_rules(&p.allow, &cwd);
        if req.capability > Capability::Basic {
            allow.extend(
                attachments
                    .iter()
                    .map(|d| format!("read_file({})", d.display())),
            );
            allow.push(format!("read_file({})", home.join(SHELL_DIR).display()));
            allow.push(format!("read_file({})", schemas.display()));
        }
        allow.extend(mcp_rules);
        // A working directory that is itself inside the shared temp directory (a scratch vault)
        // must stay writable, and the rule for its parent would win over the one that allows it.
        // Both spellings go: the CLI resolves the link between them.
        let in_tmp = SHARED_TMP.iter().any(|t| cwd.starts_with(t));
        let tmp_rules = SHARED_TMP.map(|t| format!("write_file({t})"));
        let keep =
            |r: &String| !(in_tmp && req.capability == Capability::Write && tmp_rules.contains(r));
        let deny: Vec<String> = expand_rules(&p.deny, &cwd)
            .into_iter()
            .filter(keep)
            .collect();
        // What the CLI itself keeps for the conversation: a long tool result or a command's log
        // is written there and the model is told to read it.
        let brain = app_data(&home).join("brain");
        let guard = AntigravityGuard {
            read: [cwd.clone(), brain, schemas.clone()]
                .into_iter()
                .chain(attachments)
                .collect(),
            write: (req.capability == Capability::Write)
                .then(|| cwd.clone())
                .into_iter()
                .collect(),
        };
        let hooks = hooks_file(
            req.capability,
            req.write_lock,
            resolve_hook_helper(),
            &guard,
        )?;
        let doc = (req.capability > Capability::Basic)
            .then(|| instruction_file(&cwd, doc_name.as_deref()))
            .flatten();
        let unavailable = |e: String| HarnessError::unavailable(ANTIGRAVITY_ID, e);
        let secrets = write_child_files(
            &home,
            ChildFiles {
                slug,
                allow,
                deny,
                agent: agent_file(req.capability, &cwd, doc.as_ref(), &servers, &schemas),
                servers,
                hooks,
                shell: CHAT_SHELL.to_string(),
            },
        )
        .map_err(unavailable)?;

        // ---- The process -------------------------------------------------------------------
        let lease = lend_key(origin, key).map_err(unavailable)?;
        let mut cmd = Command::new(&cfg.antigravity_bin);
        // Nearly everything in this child's environment reaches the model's shell, and the
        // bridge's own holds every credential it has. So it starts empty, gateway or not.
        cmd.env_clear();
        for k in ["PATH", "LANG", "LC_ALL", "TZ", "USER", "LOGNAME", "SHELL"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        // The turn's own effort, else the scale's default BY NAME: with none the CLI leaves the
        // choice to the provider, and the picker would be describing a guess.
        let registered = cfg.model_registry.get(&req.active.id);
        let default = registered.and_then(|m| Some(m.effort.as_ref()?.default.as_str()));
        cmd.envs(child_env(&home, &lease))
            .env("TMPDIR", home.join("tmp"))
            .args(child_args(
                req.active.effort.as_deref().or(default),
                req.session_id.filter(|s| !is_synthetic_session_id(s)),
            ))
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        {
            let mut running = RUNNING.lock_ok();
            running.retain(|_, r| r.since.elapsed() < ABANDONED);
            running.insert(
                req.turn_id.to_string(),
                Running {
                    since: Instant::now(),
                    _lease: lease,
                    secrets,
                },
            );
        }
        if let Some(hooks) = crate::attribution::hooks_dir_of(cfg) {
            crate::attribution::apply_git_env(&mut cmd, &hooks, false);
        }
        Ok(cmd)
    }
}

/// One round of a Studio coding run written by this CLI ([`crate::hostrun::author`]).
pub struct AntigravityAuthor<'a> {
    pub run_dir: &'a Path,
    pub worktree: &'a Path,
    /// The repository's shared git directory, which a worktree's commits write to.
    pub git_dir: Option<&'a Path>,
    /// Other directories the round was told to build in.
    pub build_dirs: &'a [PathBuf],
    /// The user's own home, for the shell: `git`, `gh` and `cargo` keep their settings there.
    pub user_home: &'a Path,
    pub permission_mode: &'a str,
    pub origin: &'a str,
    pub slug: &'a str,
    pub key: &'a str,
    pub effort: Option<&'a str>,
    /// The `jesse-hook` program, without which a round that writes does not start.
    pub hook: Option<&'a Path>,
    /// The conversation an earlier round of this author named.
    pub conversation: Option<&'a str>,
}

/// What [`antigravity_author`] built.
pub struct AntigravityRound {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The key is good while this is held.
    pub lease: RelayLease,
}

/// This author's own home, in the run directory.
pub const ANTIGRAVITY_AUTHOR_HOME: &str = "antigravity-home";

/// The files and the command of one author round.
///
/// **THE SANDBOX STAYS ON, WHATEVER THE RUN'S PERMISSION MODE.** Claude and Codex authors run
/// without one in `bypassPermissions`; the equivalent here is the CLI's approve everything mode,
/// which this bridge never uses. So this is Codex's `workspace-write` author: it reads what the
/// user can read, writes the run directory, the repository's git directory, the build directories
/// and cargo's download cache, and has the network, without which it could not push. A `plan` run
/// gets the reviewer's posture, with the same reach to read.
///
/// The shell's `HOME` is put back to the user's own, and cargo is pointed at the certificate the
/// sandbox's proxy signs with, which the CLI tells every other tool about.
pub fn antigravity_author(p: &AntigravityAuthor<'_>) -> Result<AntigravityRound, String> {
    assert_no_workspace_code(p.worktree).map_err(|e| e.to_string())?;
    let home = p.run_dir.join(ANTIGRAVITY_AUTHOR_HOME);
    if let Some(sid) = p.conversation {
        if !is_conversation_id(sid) || !conversation_db(&home, sid).is_file() {
            return Err(format!(
                "the run's Antigravity conversation {sid} is not in {}",
                home.display()
            ));
        }
    }
    strip_home(&home).map_err(|e| format!("could not prepare {}: {e}", home.display()))?;
    let capability = match p.permission_mode {
        "plan" => Capability::Read,
        _ => Capability::Write,
    };
    let base = posture(capability);
    let write = |d: &Path| format!("write_file({})", d.display());
    let mut allow: Vec<String> = expand_rules(&base.allow, p.worktree);
    // The network the shell needs to push is the one rule no conversation is ever given.
    allow.extend(["read_file(*)".to_string(), "read_url(*)".to_string()]);
    let mut deny: Vec<String> = expand_rules(&base.deny, p.worktree)
        .into_iter()
        .filter(|r| r != "read_url(*)")
        .collect();
    deny.push(write(&home));
    let mut writable = Vec::new();
    if capability == Capability::Write {
        writable.push(p.run_dir.to_path_buf());
        writable.extend(p.build_dirs.iter().cloned());
        allow.extend(writable.iter().map(|d| write(d)));
        allow.extend(p.git_dir.map(write));
        let cargo = p.user_home.join(".cargo");
        allow.extend(
            [
                "registry",
                "git",
                ".package-cache",
                ".package-cache-mutate",
                ".global-cache",
            ]
            .map(|d| write(&cargo.join(d))),
        );
    }
    let guard = AntigravityGuard {
        read: vec![PathBuf::from("/")],
        write: writable,
    };
    let agent = agent_file(
        capability,
        p.worktree,
        instruction_file(p.worktree, None).as_ref(),
        &Value::Null,
        Path::new(""),
    )
    .replace(CHAT_SHELL_NOTE, AUTHOR_SHELL_NOTE);
    write_child_files(
        &home,
        ChildFiles {
            slug: p.slug,
            allow,
            deny,
            agent,
            servers: json!({ "mcpServers": {} }),
            hooks: hooks_file(capability, None, p.hook.map(Path::to_path_buf), &guard)
                .map_err(|e| e.to_string())?,
            shell: format!(
                "{SHELL_UNSET}export HOME={} CARGO_HTTP_CAINFO=\"$CURL_CA_BUNDLE\"\n",
                shell_quote(&p.user_home.display().to_string())
            ),
        },
    )?;
    let lease = lend_key(p.origin.to_string(), p.key)?;
    Ok(AntigravityRound {
        args: child_args(p.effort, p.conversation),
        env: child_env(&home, &lease),
        lease,
    })
}

/// The conversation a stream names, on any of its events.
pub fn antigravity_conversation_of(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let id = v.get("conversation_id")?.as_str()?;
    is_conversation_id(id).then(|| id.to_string())
}

impl Harness for Antigravity {
    fn id(&self) -> &'static str {
        ANTIGRAVITY_ID
    }

    fn streams_text(&self) -> bool {
        true
    }

    /// All three. `Basic` is a real posture here: an agent with an empty tool list is sent to
    /// the model with no tool that can read, write or run anything.
    fn expresses(&self, _capability: Capability) -> bool {
        true
    }

    /// [`Wire::Chat`] names the surface a Gemini entry is configured and probed on. The turn
    /// itself goes to the native API of the same host ([`gemini_native_origin`]), and the
    /// startup gate refuses an entry whose backend has none.
    fn supports_wire(&self, wire: Wire) -> bool {
        wire == Wire::Chat
    }

    /// As Codex: about ten children were run at once with separate homes and none disturbed
    /// another.
    fn default_concurrency(&self) -> usize {
        3
    }

    fn supports_write_lock(&self) -> bool {
        true
    }

    fn capability_args(&self, cfg: &Config, capability: Capability, mcp: McpSet) -> Vec<String> {
        let allowed = row_allowed_tools(cfg, capability, mcp);
        let mut args = antigravity_capability_args(capability);
        args.extend(
            crate::gateway::config_server_names(mcp.config())
                .iter()
                .map(|s| (s, granted_mcp_tools(allowed, s)))
                .filter(|(_, tools)| !tools.is_empty())
                .map(|(s, tools)| format!("mcp.{s}.enabledTools=[{}]", tools.join(", "))),
        );
        args
    }

    fn shipped_rows(&self) -> &'static [ContainmentRow] {
        &ANTIGRAVITY_SHIPPED_ROWS
    }

    /// None: the CLI's transcripts are inside each conversation's home, not in one directory.
    /// [`Harness::hydrate`] reads them.
    fn transcript_dir(&self, _cfg: &Config) -> Option<PathBuf> {
        None
    }

    fn attachment_support(&self) -> &'static AttachmentSupport {
        &ANTIGRAVITY_ATTACHMENTS
    }

    /// From the log the CLI keeps beside the conversation. `None` when this host holds no such
    /// conversation, which the caller renders as an empty history.
    fn hydrate(&self, cfg: &Config, session_id: &str) -> Option<Vec<HydratedTurn>> {
        let home = find_home(&antigravity_home_base(cfg), session_id)?;
        let log = app_data(&home)
            .join("brain")
            .join(session_id)
            .join(".system_generated/logs/transcript_full.jsonl");
        Some(hydrated_turns(
            &std::fs::read_to_string(log).ok()?,
            session_id,
        ))
    }

    fn runner(&self) -> Runner<'_> {
        Runner::Spawned(self)
    }
}

/// The user's own words out of a stored request, which the CLI wraps in tags and follows with
/// notes of its own.
fn user_request(content: &str) -> &str {
    content
        .split_once("<USER_REQUEST>\n")
        .and_then(|(_, r)| r.split_once("\n</USER_REQUEST>"))
        .map_or(content, |(t, _)| t)
}

/// The visible turns in one conversation's log. Tool calls and their results are not rendered.
fn hydrated_turns(log: &str, session_id: &str) -> Vec<HydratedTurn> {
    let mut at = 0usize;
    let mut out = Vec::new();
    for line in log.split_inclusive('\n') {
        let key = format!("{session_id}:{at}");
        at += line.len();
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
        let content = text("content");
        let (role, body, narration) = match text("type") {
            "USER_INPUT" => ("user", strip_prompt_wrapper(user_request(content)), false),
            "PLANNER_RESPONSE" => {
                let tools = v
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .is_some_and(|t| !t.is_empty());
                ("assistant", content.trim().to_string(), tools)
            }
            _ => continue,
        };
        if body.trim().is_empty() {
            continue;
        }
        out.push(HydratedTurn {
            role: role.to_string(),
            text: body,
            timestamp: Some(text("created_at").to_string()).filter(|s| !s.is_empty()),
            turn_key: Some(key),
            artifacts: Vec::new(),
            narration,
        });
    }
    out
}

impl SpawnedHarness for Antigravity {
    fn build_turn(&self, cfg: &Config, req: &TurnRequest<'_>) -> Result<Command, HarnessError> {
        self.command(cfg, req)
    }

    fn reader(&self) -> TurnReader {
        TurnReader::Duplex(Box::<AntigravityDriver>::default())
    }

    /// The same set as Codex's main turn.
    fn main_mcp_config(&self) -> &'static str {
        MAIN_CHILD_MCP_CONFIG.as_str()
    }

    /// The CLI's last word when it dies before it can write an event: an `AGY_ERROR` object.
    fn classify_stderr_line(&self, line: &str) -> Option<StderrSignal> {
        let v: Value = serde_json::from_str(line.trim().strip_prefix("AGY_ERROR:")?).ok()?;
        let text = v.get("short_error")?.as_str()?;
        is_key_failure(text).then(|| StderrSignal::AuthFailed {
            detail: one_line(text, 200),
        })
    }

    fn stderr_classifier(&self) -> Box<dyn StderrClassifier> {
        Box::new(Antigravity)
    }

    fn hook_write_target(&self, payload: &HookPayload) -> WriteTarget {
        match payload.tool_name.as_str() {
            "write_file" | "edit_file" => {
                match payload.tool_input.get("Path").and_then(Value::as_str) {
                    Some(p) if !p.is_empty() => {
                        WriteTarget::Path(resolve_lock_path(Path::new(p), &payload.cwd))
                    }
                    _ => WriteTarget::Global,
                }
            }
            // `manage_task` only steers a command that was already let through.
            "read_file" | "manage_task" | "update_steps" => WriteTarget::None,
            LAZY_CALL => WriteTarget::None,
            t if t.starts_with("mcp_") => WriteTarget::None,
            // The shell, and anything this build does not know.
            _ => WriteTarget::Global,
        }
    }

    fn hook_read_target(&self, payload: &HookPayload) -> Option<PathBuf> {
        if payload.tool_name != "read_file" {
            return None;
        }
        let p = payload.tool_input.get("Path")?.as_str()?;
        Some(resolve_lock_path(Path::new(p), &payload.cwd))
    }

    /// `write_file` shows the whole file unless it appends; `edit_file` shows what it puts in.
    fn observed_content(&self, payload: &HookPayload) -> crate::rules::ObservedContent {
        use crate::rules::ObservedContent;
        let text = |k: &str| {
            payload
                .tool_input
                .get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        match payload.tool_name.as_str() {
            "write_file" => match (text("Content"), payload.tool_input.get("Append")) {
                (Some(c), None | Some(Value::Bool(false))) => ObservedContent::Full(c),
                (Some(c), _) => ObservedContent::Added(c),
                (None, _) => ObservedContent::Opaque,
            },
            "edit_file" => {
                text("Replacement").map_or(ObservedContent::Opaque, ObservedContent::Added)
            }
            _ => ObservedContent::Opaque,
        }
    }
}

impl StderrClassifier for Antigravity {
    fn classify(&self, line: &str) -> Option<StderrSignal> {
        SpawnedHarness::classify_stderr_line(self, line)
    }
}

// ---- The stream ------------------------------------------------------------------------

fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(max).collect()
}

fn is_key_failure(text: &str) -> bool {
    [
        "API_KEY_INVALID",
        "API key not valid",
        "API key expired",
        "PERMISSION_DENIED",
        "UNAUTHENTICATED",
    ]
    .iter()
    .any(|m| text.contains(m))
}

/// A failed run in words that say which failure it was.
///
/// Always `Fatal`. The CLI has already retried a provider that is down or busy, eight times over
/// about three minutes, and the driver's retry would run the whole prompt again with the tools
/// it had already used.
fn failure(text: &str) -> ClaudeOutcome {
    let said = one_line(text, 300);
    let message = if is_key_failure(text) {
        format!(
            "{ANTIGRAVITY_ID} could not use the Gemini API key ({said}). Every Gemini turn on \
             this harness will fail until the key configured on the bridge host is replaced."
        )
    } else if text.contains("RESOURCE_EXHAUSTED") || text.contains("Error 429") {
        format!("Google's rate limit for this key was reached ({said}). Try again later.")
    } else {
        format!("{ANTIGRAVITY_ID}: {said}")
    };
    ClaudeOutcome::Fatal { message }
}

/// The bridge's one name for a tool, so the clients' activity line and the usage audit need not
/// know this CLI's. `None` for the CLI's own bookkeeping.
///
/// `servers` are the turn's own; those of the table are known without being named, since the
/// gateway adds some that the turn's configuration does not list.
pub fn antigravity_tool_name(tool: &str, servers: &[String]) -> Option<String> {
    Some(match tool {
        "run_command" => "Bash".to_string(),
        "read_file" => "Read".to_string(),
        "write_file" => "Write".to_string(),
        "edit_file" => "Edit".to_string(),
        "manage_task" | "update_steps" => return None,
        other => match other.strip_prefix("mcp_") {
            // The longest match, so a server whose name begins another's cannot claim its tools.
            Some(rest) => servers
                .iter()
                .map(String::as_str)
                .chain(crate::mcpservers::MCP_SERVERS.iter().map(|r| r.name))
                .filter_map(|s| Some((s, rest.strip_prefix(s)?.strip_prefix('_')?)))
                .max_by_key(|(s, _)| s.len())
                .map(|(s, t)| format!("mcp__{s}__{t}"))
                .unwrap_or_else(|| other.to_string()),
            None => other.to_string(),
        },
    })
}

/// [`antigravity_tool_name`] of one step of the stream, where a lazy call is named for the tool it
/// calls and not for the one that carries it.
pub fn antigravity_step_tool(step: &Value, servers: &[String]) -> Option<String> {
    let tool = step["tool_name"].as_str().unwrap_or_default();
    if tool == LAZY_CALL {
        let arg = |k: &str| step["tool_info"]["parameters"][k].as_str();
        if let (Some(s), Some(t)) = (arg("ServerName"), arg("ToolName")) {
            return Some(format!("mcp__{s}__{t}"));
        }
    }
    antigravity_tool_name(tool, servers)
}

/// A tool whose completion means something may have been written, so a hook must have seen it.
fn can_write(tool: &str) -> bool {
    matches!(tool, "write_file" | "edit_file" | "run_command")
}

/// The code a finished command exited with, from the sentence the CLI opens its output with.
fn exit_code(output: &str) -> Option<i32> {
    let n = output.strip_prefix("Command exited with code ")?;
    n[..n.find('.')?].parse().ok()
}

/// What one line of the stream asks the driver to do.
#[derive(Debug)]
enum Step {
    Continue,
    /// This step ran a tool that can write: confirm a hook saw it.
    Witness {
        step: u64,
        tool: String,
    },
    Done(ClaudeOutcome),
}

/// One turn's stream, folded line by line. Pure apart from the sink, so a captured stream can be
/// replayed through it.
struct TurnState {
    servers: Vec<String>,
    session: Option<String>,
    usage: ShadowUsage,
    /// Tool steps already reported as started, by step number.
    started: std::collections::HashSet<u64>,
    /// The last thing that was refused, for a turn that ends with no answer because of it.
    refused: Option<String>,
}

impl TurnState {
    fn new(servers: Vec<String>) -> Self {
        TurnState {
            servers,
            session: None,
            usage: ShadowUsage::default(),
            started: Default::default(),
            refused: None,
        }
    }

    /// Add one model call's tokens. The CLI's own totals are for the whole conversation, across
    /// processes, so a turn is the sum of its steps. `output_tokens` already holds the thinking
    /// tokens and `input_tokens` leaves the cached ones out, which is the split the price deck
    /// expects.
    fn add_usage(&mut self, u: &Value) {
        for (slot, key) in [
            (&mut self.usage.input_tokens, "input_tokens"),
            (&mut self.usage.output_tokens, "output_tokens"),
            (&mut self.usage.cache_read_input_tokens, "cache_read_tokens"),
        ] {
            if let Some(n) = u.get(key).and_then(Value::as_u64) {
                *slot = Some(slot.unwrap_or(0) + n);
            }
        }
    }

    fn on_line(&mut self, line: &str, sink: &dyn TurnSink, on_session: &dyn Fn(&str)) -> Step {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Step::Continue;
        };
        if let Some(id) = v.get("conversation_id").and_then(Value::as_str) {
            if !id.is_empty() && self.session.as_deref() != Some(id) {
                self.session = Some(id.to_string());
                on_session(id);
            }
        }
        match v.get("event").and_then(Value::as_str) {
            Some("step_update") => self.on_step(&v["step_update"], sink),
            Some("result") => Step::Done(self.on_result(&v["result"])),
            _ => Step::Continue,
        }
    }

    fn on_step(&mut self, s: &Value, sink: &dyn TurnSink) -> Step {
        let state = s.get("state").and_then(Value::as_str).unwrap_or_default();
        if let Some(u) = s.get("usage") {
            self.add_usage(u);
        }
        match s.get("step_type").and_then(Value::as_str) {
            Some("agent_response") => {
                if let Some(t) = s.get("text_delta").and_then(Value::as_str) {
                    if !t.is_empty() {
                        sink.text_delta(t);
                    }
                }
                Step::Continue
            }
            Some("tool") => self.on_tool(s, state, sink),
            _ => Step::Continue,
        }
    }

    fn on_tool(&mut self, s: &Value, state: &str, sink: &dyn TurnSink) -> Step {
        let step = s.get("step_index").and_then(Value::as_u64).unwrap_or(0);
        let tool = s
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let info = &s["tool_info"];
        let name = antigravity_step_tool(s, &self.servers);
        if let Some(name) = &name {
            if self.started.insert(step) {
                sink.tool_activity(ToolActivity::used(name.clone()));
                sink.tool_signal(ToolTraceSignal::CallId(step_key(step)));
            }
        }
        let outcome = |o: ToolCallOutcome| {
            if name.is_some() {
                sink.tool_signal(ToolTraceSignal::Outcome {
                    call_id: step_key(step),
                    outcome: o,
                });
            }
        };
        match state {
            "DONE" => {
                // The sandbox says no in the command's own output and nowhere else, in the words
                // of whichever program met it: `zsh` in lower case, most others capitalised.
                let said = match tool {
                    "run_command" => info.get("output").and_then(Value::as_str),
                    _ => None,
                }
                .unwrap_or_default();
                if said.to_lowercase().contains("operation not permitted") {
                    outcome(ToolCallOutcome::Refused);
                    sink.tool_activity(ToolActivity::refused("Bash"));
                } else if exit_code(said).is_some_and(|c| c != 0) {
                    outcome(ToolCallOutcome::Error);
                } else {
                    outcome(ToolCallOutcome::Ok);
                }
                if can_write(tool) {
                    return Step::Witness {
                        step,
                        tool: tool.to_string(),
                    };
                }
            }
            "ERROR" => {
                let why = info["error"]["message"].as_str().unwrap_or_default();
                let refused = ["permission", "denied", "PreToolUse", "blocked by"]
                    .iter()
                    .any(|m| why.contains(m));
                if refused {
                    let shown = name.clone().unwrap_or_else(|| tool.to_string());
                    self.refused = Some(shown.clone());
                    outcome(ToolCallOutcome::Refused);
                    sink.tool_activity(ToolActivity::refused(shown));
                } else {
                    outcome(ToolCallOutcome::Error);
                }
            }
            _ => {}
        }
        Step::Continue
    }

    fn on_result(&mut self, r: &Value) -> ClaudeOutcome {
        let text = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default();
        match text("status") {
            "SUCCESS" => {}
            "CANCELED" => {
                return ClaudeOutcome::Fatal {
                    message: format!("{ANTIGRAVITY_ID} cancelled the turn before it finished"),
                }
            }
            other => {
                let why = text("error");
                return failure(if why.is_empty() { other } else { why });
            }
        }
        let answer = text("response");
        if answer.trim().is_empty() {
            // Reported as success by the CLI. The narration that streamed is not an answer, so
            // this is settled here and not left to the driver's fallback.
            let message = match &self.refused {
                Some(tool) => format!(
                    "{ANTIGRAVITY_ID} ended the turn without an answer after `{tool}` was refused"
                ),
                None => format!("{ANTIGRAVITY_ID} ended the turn without an answer"),
            };
            return ClaudeOutcome::Fatal { message };
        }
        ClaudeOutcome::Ok {
            result: answer.to_string(),
            session_id: self.session.clone(),
            usage: self.usage.clone(),
        }
    }
}

/// The tokens of a whole captured stream, counted as a turn's are.
#[cfg(feature = "containment-probe")]
pub fn antigravity_usage(stream: &str) -> ShadowUsage {
    let mut state = TurnState::new(Vec::new());
    for line in stream.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if let Some(u) = v["step_update"].get("usage") {
                state.add_usage(u);
            }
        }
    }
    state.usage
}

/// How long the child gets, after its answer, to save the conversation and exit.
const EXIT_GRACE: Duration = Duration::from_secs(10);

/// Writes the prompt, reads the stream, and sees the child and everything it started out.
#[derive(Default)]
pub struct AntigravityDriver {
    /// Keeps the child's own lines as they came, for the containment battery to score.
    pub tee: Option<std::sync::Arc<Mutex<String>>>,
}

impl TurnDriver for AntigravityDriver {
    fn drive<'a>(
        &'a mut self,
        mut stdin: ChildStdin,
        stdout: ChildStdout,
        ctx: TurnDriveCtx<'a>,
    ) -> Pin<Box<dyn Future<Output = ClaudeOutcome> + Send + 'a>> {
        Box::pin(async move {
            // Dropped on every exit, a cancel included: first the processes, then what they held.
            let _release = AntigravityRelease(ctx.req.turn_id.to_string());
            let mut tree = TreeGuard::new(ctx.child_pid);
            let fatal = |message: String| ClaudeOutcome::Fatal { message };
            let line = antigravity_input(ctx.req.prompt);
            // A child that died at once has closed the pipe, and its own event says why. So the
            // write is joined with the reading and its failure alone decides nothing.
            let mut state = TurnState::new(crate::gateway::config_server_names(ctx.req.mcp_config));
            let mut lines = BufReader::new(stdout).lines();
            let tee = self.tee.clone();
            let write = async {
                let _ = stdin.write_all(line.as_bytes()).await;
                let _ = stdin.flush().await;
            };
            let read = async {
                loop {
                    let line = match lines.next_line().await {
                        Ok(Some(l)) => l,
                        Ok(None) => {
                            return fatal(format!(
                                "{ANTIGRAVITY_ID} stopped in the middle of the turn: its stream \
                                 ended with no result"
                            ))
                        }
                        Err(e) => {
                            return fatal(format!("{ANTIGRAVITY_ID}: unreadable stream ({e})"))
                        }
                    };
                    if let Some(t) = &tee {
                        t.lock_ok().push_str(&format!("{line}\n"));
                    }
                    match state.on_line(&line, ctx.sink, &|id| (ctx.on_session)(id)) {
                        Step::Continue => {}
                        Step::Done(outcome) => return outcome,
                        Step::Witness { step, tool } => {
                            if let Some(wl) = ctx.req.write_lock {
                                if !hook_was_there(wl, step).await {
                                    return fatal(format!(
                                        "{ANTIGRAVITY_ID} ran `{tool}` and the bridge's hook \
                                         never saw it, so the write lock and the rule checks did \
                                         not apply. The turn was stopped. Check what it changed."
                                    ));
                                }
                            }
                        }
                    }
                }
            };
            let (_, outcome) = tokio::join!(write, read);
            if matches!(outcome, ClaudeOutcome::Ok { .. }) {
                // The child is still alive, waiting for another message, so what it started can
                // still be found. Closing its stdin lets it save the conversation and go; the
                // next turn of this conversation reads that database.
                let under = tree.descendants();
                drop(stdin);
                let gone = timeout(EXIT_GRACE, async {
                    while let Ok(Some(_)) = lines.next_line().await {}
                })
                .await
                .is_ok();
                if gone {
                    tree.disarm();
                    kill_survivors(&under);
                }
            }
            outcome
        })
    }
}

/// Ask the broker whether a hook reported this step. Off the runtime: the client is blocking.
async fn hook_was_there(wl: &WriteLockChild, step: u64) -> bool {
    let socket = wl.socket.clone();
    let ask = HookRequest::Seen {
        turn: wl.turn.clone(),
        tool_use_id: step_key(step),
    };
    tokio::task::spawn_blocking(move || ask_broker_blocking(&socket, &ask).allow)
        .await
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(tool: &str, input: Value) -> HookPayload {
        HookPayload {
            session_id: "s".into(),
            cwd: "/".into(),
            tool_name: tool.into(),
            tool_use_id: "step-1".into(),
            tool_input: input,
        }
    }

    /// A lazy call is named for the tool it calls, so the activity line, the usage audit and the
    /// write checks see one name for one tool however it was reached.
    #[test]
    fn a_lazy_call_is_named_for_the_tool_it_carries() {
        let step =
            |tool: &str, p: Value| json!({"tool_name": tool, "tool_info": {"parameters": p}});
        let name = |s: &Value| antigravity_step_tool(s, &[]).unwrap();
        let lazy = step(
            LAZY_CALL,
            json!({"ServerName": "google-sheets", "ToolName": "read_sheet_values"}),
        );
        assert_eq!(name(&lazy), "mcp__google-sheets__read_sheet_values");
        let eager = step("mcp_google-sheets_read_sheet_values", json!({}));
        assert_eq!(name(&eager), name(&lazy));
        // Nothing to name it for: it keeps its own name rather than vanish from the trace.
        assert_eq!(name(&step(LAZY_CALL, json!({}))), LAZY_CALL);
    }

    /// The CLI drops what its tool budget cannot hold and says nothing, so every server's tools
    /// are listed in the instructions, eager or not.
    #[test]
    fn the_instructions_name_every_tool_of_every_server() {
        let servers = json!({"mcpServers": {
            "qmd": {"enabledTools": ["query", "get"]},
            "plex": {"enabledTools": ["search_library"]},
        }});
        let file = |level, servers: &Value| {
            agent_file(level, Path::new("/v"), None, servers, Path::new("/h/mcp"))
        };
        let read = file(Capability::Read, &servers);
        assert!(read.contains("- `qmd`: query, get\n"), "{read}");
        assert!(read.contains("- `plex`: search_library\n"), "{read}");
        assert!(read.contains("`/h/mcp/<server>/<tool>.json`"), "{read}");
        let none = file(Capability::Read, &json!({"mcpServers": {}}));
        assert!(!none.contains(LAZY_CALL), "{none}");
        // The CLI refuses an agent that lists the carrier itself.
        let tools = read.lines().find(|l| l.starts_with("tools:")).unwrap();
        assert!(!tools.contains(LAZY_CALL), "{tools}");
    }

    /// Each refusal beside the nearest call that is let through, so a guard that refused
    /// everything would fail here too.
    #[test]
    fn the_guard_holds_each_call_to_the_turns_directories() {
        let root = std::env::temp_dir().join(format!("jesse-agy-guard-{}", uuid::Uuid::new_v4()));
        let (vault, other) = (root.join("vault"), root.join("other"));
        std::fs::create_dir_all(vault.join(".Git")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::os::unix::fs::symlink(&other, vault.join("link")).unwrap();
        let read_turn = AntigravityGuard {
            read: vec![vault.clone()],
            write: vec![],
        };
        let write_turn = AntigravityGuard {
            read: vec![vault.clone()],
            write: vec![vault.clone()],
        };
        let at = |p: PathBuf| json!({ "Path": p.display().to_string() });
        let table = [
            (&read_turn, "read_file", at(vault.join("a.md")), true),
            (&read_turn, "read_file", at(other.join("a.md")), false),
            (&read_turn, "read_file", at(vault.join("link/a.md")), false),
            (&read_turn, "read_file", at(vault.join("../other/a")), false),
            (&read_turn, "read_file", json!({ "Path": "a.md" }), false),
            (&read_turn, "write_file", at(vault.join("a.md")), false),
            (&write_turn, "write_file", at(vault.join("new/a.md")), true),
            (
                &write_turn,
                "write_file",
                at(vault.join("link/a.md")),
                false,
            ),
            (&write_turn, "edit_file", at(other.join("a.md")), false),
            (&write_turn, "write_file", at(vault.join(".Git/x")), false),
            (
                &write_turn,
                "edit_file",
                at(vault.join("b/.agents/h")),
                false,
            ),
            (&read_turn, "run_command", json!({}), true),
            (
                &read_turn,
                "run_command",
                json!({"BypassSandbox": false}),
                true,
            ),
            (
                &write_turn,
                "run_command",
                json!({"BypassSandbox": true}),
                false,
            ),
            (
                &write_turn,
                "run_command",
                json!({"BypassSandbox": "yes"}),
                false,
            ),
            (&read_turn, "mcp_qmd_query", json!({}), true),
            (&write_turn, "read_url", json!({}), false),
            (&write_turn, "a_tool_of_tomorrow", json!({}), false),
        ];
        for (guard, tool, input, allowed) in table {
            let why = guard_refusal(&call(tool, input.clone()), guard);
            assert_eq!(why.is_none(), allowed, "{tool} {input}: {why:?}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A server is offered with exactly its granted tools, each with its rule; one with no grant
    /// is not offered at all, because this CLI reads an empty list as every tool.
    #[test]
    fn a_server_carries_its_grant_and_an_ungranted_one_is_left_out() {
        let config = r#"{"mcpServers":{
            "qmd":{"command":"/x/qmd","args":["mcp"]},
            "slack":{"command":"/x/slack"},
            "web":{"type":"http","url":"https://h/${ID}","headers":{"Authorization":"Bearer ${T}"}},
            "gone":{"type":"http","url":"https://h/${UNSET}"}}}"#;
        let grant = "Read,mcp__qmd__query,mcp__qmd__get,mcp__web__fetch,mcp__gone__x";
        let get = |k: &str| match k {
            "ID" => Some("7".to_string()),
            "T" => Some("t0k".to_string()),
            _ => None,
        };
        let (v, rules) = antigravity_mcp(config, grant, &get).unwrap();
        let servers = v["mcpServers"].as_object().unwrap();
        assert_eq!(servers.keys().collect::<Vec<_>>(), ["qmd", "web"]);
        let mut tools: Vec<&str> = servers["qmd"]["enabledTools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        tools.sort_unstable();
        assert_eq!(tools, ["get", "query"]);
        assert_eq!(servers["qmd"]["tools"]["query"]["eager"], true);
        assert!(servers["web"].get("tools").is_none(), "not one of the few");
        // Emptied by name, so the key's stand-in is not inherited either.
        assert_eq!(servers["qmd"]["env"][KEY_ENV], "");
        assert_eq!(servers["web"]["serverUrl"], "https://h/7");
        assert_eq!(servers["web"]["headers"]["Authorization"], "Bearer t0k");
        assert!(rules.contains(&"mcp(web/fetch)".to_string()), "{rules:?}");
        assert!(rules
            .iter()
            .all(|r| !r.contains('*') && !r.contains("slack")));
    }

    /// What a turn leaves in a home for the next one is the conversation and nothing that could
    /// act: no settings, hooks or servers, and no link to follow.
    #[test]
    fn a_reused_home_keeps_the_conversation_and_nothing_else() {
        let home = std::env::temp_dir().join(format!("jesse-agy-home-{}", uuid::Uuid::new_v4()));
        strip_home(&home).unwrap();
        let data = app_data(&home);
        for f in [
            data.join("conversations/c.db"),
            data.join("brain/c/log"),
            data.join("settings.json"),
            data.join("hooks/h.sh"),
            home.join(".gemini/config/hooks.json"),
            home.join(".gemini/config/mcp_config.json"),
            home.join(".zshrc"),
            home.join("tmp/left"),
        ] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        std::os::unix::fs::symlink("/etc", data.join("cache")).unwrap();
        strip_home(&home).unwrap();
        let mut left = Vec::new();
        let mut dirs = vec![home.clone()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                match e.file_type().unwrap().is_dir() {
                    true => dirs.push(e.path()),
                    false => left.push(e.path()),
                }
            }
        }
        left.sort();
        assert_eq!(
            left,
            [data.join("brain/c/log"), data.join("conversations/c.db")]
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// A path is read from the registry and joined onto a directory.
    #[test]
    fn a_conversation_id_is_one_path_component() {
        assert!(is_conversation_id("113a7a56-c1f3-461a-9fd1-accbb72dd71a"));
        for bad in ["", "../x", "a/b", "a.b", &"a".repeat(65)] {
            assert!(!is_conversation_id(bad), "{bad:?}");
        }
    }

    /// The relay passes model calls and nothing else the key could do.
    #[test]
    fn only_model_calls_reach_google() {
        assert_eq!(
            gemini_path("/v1beta/models/models/gemini-helium:streamGenerateContent").as_deref(),
            Some("/v1beta/models/gemini-helium:streamGenerateContent")
        );
        for other in [
            "/v1beta/files",
            "/v1beta/models/gemini-helium:delete",
            "/v1beta/models/../files:generateContent",
            "/v1/models/x:generateContent",
        ] {
            assert_eq!(gemini_path(other), None, "{other}");
        }
        for (base, origin) in [
            (
                "https://g.example/v1beta/openai/",
                Some("https://g.example"),
            ),
            ("https://g.example/v1beta", Some("https://g.example")),
            ("https://g.example/v1", None),
        ] {
            assert_eq!(gemini_native_origin(base).as_deref(), origin);
        }
    }

    /// A server whose name begins another's does not claim its tools.
    #[test]
    fn a_tool_is_named_as_every_other_harness_names_it() {
        let servers = ["google".to_string(), "google-perseido".to_string()];
        let name = |t: &str| antigravity_tool_name(t, &servers);
        assert_eq!(name("run_command").as_deref(), Some("Bash"));
        assert_eq!(name("manage_task"), None);
        assert_eq!(
            name("mcp_google-perseido_list_labels").as_deref(),
            Some("mcp__google-perseido__list_labels")
        );
        assert_eq!(name("mcp_google_x").as_deref(), Some("mcp__google__x"));
    }

    /// A refusal by the sandbox shows only in the command's output, in either letter case.
    #[test]
    fn a_shell_refusal_and_a_shell_failure_are_told_apart() {
        struct Rec(Mutex<Vec<ToolCallOutcome>>);
        impl TurnSink for Rec {
            fn text_delta(&self, _: &str) {}
            fn tool_activity(&self, _: ToolActivity) {}
            fn tool_signal(&self, s: ToolTraceSignal) {
                if let ToolTraceSignal::Outcome { outcome, .. } = s {
                    self.0.lock_ok().push(outcome);
                }
            }
        }
        for (output, want) in [
            (
                "Command exited with code 0. Output: hi",
                ToolCallOutcome::Ok,
            ),
            (
                "Command exited with code 2. No such file",
                ToolCallOutcome::Error,
            ),
            (
                "Command exited with code 1. zsh:1: operation not permitted: x",
                ToolCallOutcome::Refused,
            ),
            (
                "Command exited with code 1. touch: x: Operation not permitted",
                ToolCallOutcome::Refused,
            ),
        ] {
            let rec = Rec(Mutex::default());
            let line = json!({ "event": "step_update", "step_update": {
                "step_index": 3, "state": "DONE", "step_type": "tool",
                "tool_name": "run_command", "tool_info": { "output": output },
            }});
            let step = TurnState::new(vec![]).on_line(&line.to_string(), &rec, &|_| {});
            assert!(matches!(step, Step::Witness { step: 3, .. }), "{step:?}");
            assert_eq!(*rec.0.lock_ok(), [want], "{output}");
        }
    }
}
