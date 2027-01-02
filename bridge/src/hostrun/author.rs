//! **THE AUTHOR** (DJ44): which agent writes a Studio run's code.
//!
//! Every Studio run used to be authored by Claude Code on the Studio's own login. A run now
//! records its author ([`Author`]): `claude` (as before), `codex` (OpenAI's `codex exec`, on the
//! bridge's Codex login), `kimi` (Claude Code pointed at Fireworks' `/v1/messages`, with the
//! Kimi key, exactly as the Kimi reviewer runs) or `antigravity` (Google's CLI on the
//! `gemini-pro` entry's model, in its own sandbox; on the Studio, by name). The draft's `devjob-agent:` or the start's
//! `agent` asks for one ([`AgentChoice`]); `any`, the default, means Claude unless Claude is
//! held.
//!
//! **Overflow, at every round (DJ57).** An `any` run's author is picked at the start of every
//! round, not only its first ([`round_author`]): Claude whenever Claude is not held (a run
//! paused for the usage limit, or pacing); else the run's current author while it is a healthy
//! agent of `[devjob] overflow_agents` (default [`DEFAULT_OVERFLOW_AGENTS`]); else the first
//! healthy one; else the round waits for Claude. Health is the reviewer's: the registry entry
//! [`Author::registry_id`] names must pass [`super::Reviewer::check`]. So a run that overflowed to
//! Codex returns to Claude at its next round once Claude is free, and a Claude run whose next
//! round finds Claude held goes on on Codex rather than waiting. The switch happens only between
//! rounds; the worktree, the branch and its saved work carry the run across, and the new author
//! starts a session of its own ([`fresh_round_text`]). Each round records its author and why it
//! changed ([`switch_reason`]). A run asked for `claude`, `codex` or `kimi` by name keeps that
//! author for life. A paused Claude run resumes on Claude: its resume is the hold's probe.
//!
//! **Who reviews.** An author never reviews its own run: a Codex run is reviewed by Claude
//! ([`CLAUDE_REVIEWER`]) when Claude is not held, else by Kimi; a Kimi or Antigravity run by
//! Codex. A start or
//! draft that names the author itself as a reviewer is refused. The start review's reviewers are
//! checked again when it opens, against the author of the round that made the head.
//!
//! What the runner needs to start the author is on the run's record ([`AuthorLaunch`]): the
//! program, the model, its arguments and, for Kimi, the base URL. Never a key: the Kimi key goes
//! from the bridge to the runner's launchd job ([`AUTHOR_TOKEN_ENV`]) and the job file is
//! rewritten without it once launchd has read it; Codex logs in from a copy of the bridge's
//! own `auth.json` in the run's `CODEX_HOME`, as the Codex reviewer's home is seeded.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Who authors a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    Claude,
    Codex,
    Kimi,
    /// Gemini through Google's Antigravity CLI. On the Studio only, and only when it is asked
    /// for: it is in neither list of defaults.
    Antigravity,
}

/// The front matter key a draft names its author with.
pub const AGENT_KEY: &str = "devjob-agent";

/// `[devjob] overflow_agents` when unset.
pub const DEFAULT_OVERFLOW_AGENTS: [&str; 2] = ["codex", "kimi"];

/// The registry entry that reviews for Claude when a Codex run is reviewed and Claude is not
/// held: the Studio's own login.
pub const CLAUDE_REVIEWER: &str = "opus";

/// The runner's own variable (never the agent's) carrying the Kimi or Gemini key from the bridge to
/// the runner for one round. The runner hands Kimi's to the agent as `ANTHROPIC_AUTH_TOKEN`, and
/// keeps Gemini's: that agent is given a stand-in ([`crate::keyrelay`]).
pub const AUTHOR_TOKEN_ENV: &str = "JESSE_RUN_AUTHOR_TOKEN";

/// The registry entry a Codex author's health, model and login come from.
pub const CODEX_REGISTRY_ID: &str = "codex-write";

/// The registry entry a Kimi author's health, base URL, key and model come from.
pub const KIMI_REGISTRY_ID: &str = "kimi";

/// The registry entry an Antigravity author's health, base URL, key and model come from.
pub const ANTIGRAVITY_REGISTRY_ID: &str = "gemini-pro";

/// A Codex author's own `CODEX_HOME`, in the run directory.
pub const CODEX_HOME_DIR: &str = "codex-home";

impl Author {
    pub fn parse(raw: &str) -> Result<Author, String> {
        match raw.trim() {
            "claude" => Ok(Author::Claude),
            "codex" => Ok(Author::Codex),
            "kimi" => Ok(Author::Kimi),
            "antigravity" => Ok(Author::Antigravity),
            other => Err(format!(
                "agent {other:?} is not one of claude, codex, kimi, antigravity"
            )),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Author::Claude => "claude",
            Author::Codex => "codex",
            Author::Kimi => "kimi",
            Author::Antigravity => "antigravity",
        }
    }

    /// How a push and a report name it.
    pub fn label(self) -> &'static str {
        match self {
            Author::Claude => "Claude",
            Author::Codex => "Codex",
            Author::Kimi => "Kimi",
            Author::Antigravity => "Antigravity",
        }
    }

    /// The registry entry whose health and credentials are this author's: the same entries the
    /// reviewer and its fallback use, named here on their own so a change to the reviewer
    /// defaults never moves an author. `None` for Claude, which is the Studio's own login.
    pub fn registry_id(self) -> Option<&'static str> {
        match self {
            Author::Claude => None,
            Author::Codex => Some(CODEX_REGISTRY_ID),
            Author::Kimi => Some(KIMI_REGISTRY_ID),
            Author::Antigravity => Some(ANTIGRAVITY_REGISTRY_ID),
        }
    }

    /// Who reviews this author's run in place of the author itself, in order. Claude only when
    /// it is not held.
    pub fn stand_in_reviewers(self, claude_held: bool) -> Vec<&'static str> {
        let claude = (!claude_held).then_some(CLAUDE_REVIEWER);
        match self {
            Author::Claude => Vec::new(),
            Author::Codex => claude
                .into_iter()
                .chain(Author::Kimi.registry_id())
                .collect(),
            Author::Kimi | Author::Antigravity => Author::Codex
                .registry_id()
                .into_iter()
                .chain(claude)
                .collect(),
        }
    }
}

/// Who authors the next round of an `any` run (DJ57), picked at every round start on both
/// hosts: Claude whenever Claude is not held (`claude_held`), else the run's current author
/// when it is an overflow agent of `overflow` that is still `healthy`, else the first healthy
/// agent of `overflow`. `None` when Claude is held and no overflow agent is healthy: the round
/// waits for Claude, as it always has.
pub fn round_author(
    claude_held: bool,
    current: Option<Author>,
    overflow: &[Author],
    healthy: impl Fn(Author) -> bool,
) -> Option<Author> {
    if !claude_held {
        return Some(Author::Claude);
    }
    let current = current.filter(|c| *c != Author::Claude && overflow.contains(c));
    if let Some(c) = current.filter(|c| healthy(*c)) {
        return Some(c);
    }
    // Each agent is asked once: a current one that is not healthy is not asked again.
    overflow
        .iter()
        .copied()
        .filter(|a| Some(*a) != current)
        .find(|a| healthy(*a))
}

/// Why round `n`'s author `to` is not the previous round's `from` (DJ57): `Claude free again`
/// on a return to Claude, else what held Claude (`held`), naming an overflow agent that is no
/// longer available. `None` when the author did not change.
pub fn switch_reason(from: Author, to: Author, held: &str) -> Option<String> {
    if from == to {
        return None;
    }
    Some(match (from, to) {
        (_, Author::Claude) => "Claude free again".to_string(),
        (Author::Claude, _) => held.to_string(),
        (prev, _) => format!("{held}, and {} is not available", prev.label()),
    })
}

/// What a start or a draft asks to author a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentChoice {
    Claude,
    Codex,
    Kimi,
    Antigravity,
    /// Claude, or an overflow agent while Claude is held, picked again at every round. The
    /// default.
    Any,
}

impl AgentChoice {
    pub const NAMES: [&'static str; 5] = ["claude", "codex", "kimi", "antigravity", "any"];

    pub fn parse(raw: &str) -> Result<AgentChoice, String> {
        match raw.trim() {
            "claude" => Ok(AgentChoice::Claude),
            "codex" => Ok(AgentChoice::Codex),
            "kimi" => Ok(AgentChoice::Kimi),
            "antigravity" => Ok(AgentChoice::Antigravity),
            "any" => Ok(AgentChoice::Any),
            "gemini" => Err(
                "agent \"gemini\": the Studio runs claude, codex, kimi or antigravity (or \
                 any); gemini runs on the cluster only. Gemini on the Studio is agent \
                 \"antigravity\""
                    .into(),
            ),
            other => Err(format!(
                "agent {other:?} is not one of claude, codex, kimi, antigravity, any"
            )),
        }
    }

    /// The author this choice fixes, before any start: `None` for `any`.
    pub fn fixed(self) -> Option<Author> {
        match self {
            AgentChoice::Claude => Some(Author::Claude),
            AgentChoice::Codex => Some(Author::Codex),
            AgentChoice::Kimi => Some(Author::Kimi),
            AgentChoice::Antigravity => Some(Author::Antigravity),
            AgentChoice::Any => None,
        }
    }
}

const STUDIO_TABLE: &str = "[devjob]";

/// `[devjob] overflow_agents`, checked: each an author other than Claude, no repeats.
pub fn parse_overflow(raw: &[String]) -> Result<Vec<Author>, String> {
    parse_overflow_in(STUDIO_TABLE, raw)
}

/// [`parse_overflow`] for the table `table` names (`[devjob]` or `[devjob.cloud]`).
pub fn parse_overflow_in(table: &str, raw: &[String]) -> Result<Vec<Author>, String> {
    let mut out = Vec::new();
    for s in raw {
        let a = Author::parse(s).map_err(|e| format!("{table} overflow_agents: {e}"))?;
        if a == Author::Antigravity && table != STUDIO_TABLE {
            return Err(format!(
                "{table} overflow_agents: {CLOUD_HAS_NO_ANTIGRAVITY}"
            ));
        }
        if a == Author::Claude {
            return Err(format!(
                "{table} overflow_agents: claude is the agent that is held; name codex or kimi"
            ));
        }
        if out.contains(&a) {
            return Err(format!(
                "{table} overflow_agents: {} is named twice",
                a.id()
            ));
        }
        out.push(a);
    }
    Ok(out)
}

/// Why a cloud run is not written by Antigravity.
const CLOUD_HAS_NO_ANTIGRAVITY: &str =
    "agent \"antigravity\" runs on the Studio only; the cloud's own Gemini agent is \"gemini\"";

/// What a cloud start, or a draft a cloud run is made from, asks to author it (DJ45): the
/// Studio's choices ([`AgentChoice`]), or Gemini, which only the cloud runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudChoice {
    Gemini,
    Choice(AgentChoice),
}

impl CloudChoice {
    /// `claude`, `codex`, `kimi`, `any` (as on the Studio) or `gemini`.
    pub fn parse(raw: &str) -> Result<CloudChoice, String> {
        match raw.trim() {
            "gemini" => Ok(CloudChoice::Gemini),
            "antigravity" => Err(CLOUD_HAS_NO_ANTIGRAVITY.into()),
            other => AgentChoice::parse(other)
                .map(CloudChoice::Choice)
                .map_err(|_| {
                    format!("agent {other:?} is not one of claude, codex, kimi, gemini, any")
                }),
        }
    }
}

/// A draft's `devjob-agent:` for a run the cloud may take: as [`draft_agent`], with `gemini`
/// allowed. `None` when absent or empty.
pub fn draft_cloud_agent(path: &str, src: &str) -> Result<Option<CloudChoice>, String> {
    draft_agent_with(path, src, CloudChoice::parse)
}

/// `[devjob.cloud] credential_retry_minutes` when unset: how long an overflow agent whose cloud
/// credential failed is passed over before the cloud tries it again.
pub const DEFAULT_CREDENTIAL_RETRY_MINUTES: u64 = 60;

/// The program a cloud Job runs for an author: the image's own `codex`, and Claude Code
/// (`claude`) for Claude and Kimi.
pub fn cloud_program(a: Author) -> &'static str {
    match a {
        Author::Codex => "codex",
        Author::Claude | Author::Kimi => "claude",
        // Refused before a Job is built ([`CloudChoice::parse`]); named for its own program so
        // that a Job could only fail to start, never run as another agent.
        Author::Antigravity => "agy",
    }
}

/// The cluster Secret keys an author's cloud credential is read from, as a push names them.
pub fn cloud_credential_keys(a: Author) -> &'static str {
    match a {
        Author::Codex => "CODEX_AUTH_JSON or OPENAI_API_KEY",
        Author::Kimi => "FIREWORKS_API_KEY",
        Author::Antigravity => "GEMINI_API_KEY",
        Author::Claude => "ANTHROPIC_API_KEY or CLAUDE_CODE_OAUTH_TOKEN",
    }
}

/// A draft's `devjob-agent:`. `None` when absent or empty; an unknown value is refused.
pub fn draft_agent(path: &str, src: &str) -> Result<Option<AgentChoice>, String> {
    draft_agent_with(path, src, AgentChoice::parse)
}

/// A draft's `devjob-agent:`, its value read by `parse`: one reading of the field for both
/// hosts, which differ only in the values they take ([`draft_agent`], [`draft_cloud_agent`]).
fn draft_agent_with<T>(
    path: &str,
    src: &str,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<Option<T>, String> {
    match super::fm(src, AGENT_KEY) {
        None => Ok(None),
        Some(v) => match super::unquote(super::strip_comment(&v)).as_str() {
            "" => Ok(None),
            v => parse(v)
                .map(Some)
                .map_err(|e| format!("{path}: {AGENT_KEY} {}", e.trim_start_matches("agent "))),
        },
    }
}

/// Which author a reviewer is, by its registry entry: a model on the Codex harness is Codex, one
/// on the Antigravity harness is Antigravity, the `kimi` entry is Kimi. Anything else is neither (a Claude reviewer reviewing a Claude run
/// is what the bridge has always allowed).
pub fn author_of_reviewer(id: &str, harness: &str) -> Option<Author> {
    if harness == crate::harness::CODEX_ID {
        Some(Author::Codex)
    } else if harness == crate::harness::ANTIGRAVITY_ID {
        Some(Author::Antigravity)
    } else if Author::Kimi.registry_id() == Some(id) {
        Some(Author::Kimi)
    } else {
        None
    }
}

/// What the runner needs to start an author other than Claude, recorded on the run when that author
/// takes a round. Never a key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorLaunch {
    /// The program: `codex` for Codex, `claude` for Kimi, `agy` for Antigravity.
    pub program: String,
    /// The model slug the author runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Codex's model arguments (`-c model=…`, its effort), as the reviewer's entry gives them;
    /// an Antigravity author's effort, alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Kimi's `/v1/messages` base URL, or the Gemini API root of an Antigravity author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Where Codex's login is copied from: the bridge's canonical `CODEX_HOME`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_login_home: Option<String>,
}

/// One author's launch material, and for Kimi its key, as the bridge holds them now.
pub struct AuthorKit {
    pub launch: AuthorLaunch,
    /// Kimi's key, or the Gemini key of an Antigravity author: handed to the runner's job only, never written to the record.
    pub token: Option<String>,
}

impl std::fmt::Debug for AuthorKit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthorKit")
            .field("launch", &self.launch)
            .field("token", &self.token.as_ref().map(|_| "<set>"))
            .finish()
    }
}

/// Where the bridge gets an author's launch material: the model registry in production
/// ([`AppAuthors`]), a fake in tests. Attached with [`super::HostRuns::attach_authors`]; until it
/// is, no run overflows and a `codex` or `kimi` start is refused.
pub trait Authors: Send + Sync {
    fn kit(&self, author: Author) -> Result<AuthorKit, String>;

    /// The model an author runs, by the same resolution as its kit, without needing its
    /// credential: what a cloud Job is given as `CODEX_MODEL` or `KIMI_MODEL` (DJ45), so one
    /// setting names the model on both hosts. `None` leaves the image's default.
    fn model(&self, author: Author) -> Option<String> {
        self.kit(author).ok().and_then(|k| k.launch.model)
    }
}

/// The bridge's own: the Codex binary and the `codex-write` entry's model, the `kimi` entry's
/// `(base_url, key, model)` and the Studio's `claude`.
pub struct AppAuthors {
    pub cfg: std::sync::Arc<crate::Config>,
    pub claude: String,
}

impl Authors for AppAuthors {
    fn model(&self, author: Author) -> Option<String> {
        let entry = self
            .cfg
            .model_registry
            .get(author.registry_id()?)
            .and_then(|m| crate::ActiveModel::from_registry(m).env)
            .map(|(_, _, model)| model);
        cloud_model(author, entry, |k| std::env::var(k).ok())
    }

    fn kit(&self, author: Author) -> Result<AuthorKit, String> {
        let Some(id) = author.registry_id() else {
            return Err("claude needs no kit".into());
        };
        let Some(m) = self.cfg.model_registry.get(id) else {
            return Err(format!("{} is not a model this bridge knows", id));
        };
        let active = crate::ActiveModel::from_registry(m);
        match author {
            Author::Codex => Ok(AuthorKit {
                launch: codex_launch(
                    &active,
                    &self.cfg.codex_bin,
                    &crate::harness::codex_canonical_home(&self.cfg).to_string_lossy(),
                )?,
                token: None,
            }),
            Author::Kimi => {
                let Some((base_url, token, model)) = active.env.clone() else {
                    return Err(format!("{id} has no Fireworks key on this bridge"));
                };
                Ok(AuthorKit {
                    launch: AuthorLaunch {
                        program: self.claude.clone(),
                        model: Some(model),
                        args: Vec::new(),
                        base_url: Some(base_url),
                        codex_login_home: None,
                    },
                    token: Some(token),
                })
            }
            Author::Antigravity => {
                let Some((base_url, token, model)) = active.env.clone() else {
                    return Err(format!("{id} has no Gemini API key on this bridge"));
                };
                if m.harness != crate::harness::ANTIGRAVITY_ID {
                    return Err(format!("{id} does not run on the Antigravity harness"));
                }
                let origin = crate::harness::gemini_native_origin(&base_url)
                    .ok_or_else(|| format!("{id}'s backend is not a Gemini API root"))?;
                Ok(AuthorKit {
                    launch: AuthorLaunch {
                        program: self.cfg.antigravity_bin.clone(),
                        model: Some(model),
                        args: m.effort.iter().map(|e| e.default.clone()).collect(),
                        base_url: Some(origin),
                        codex_login_home: None,
                    },
                    token: Some(token),
                })
            }
            Author::Claude => unreachable!(),
        }
    }
}

/// The model a cloud Job of `author` runs: its registry entry's (`entry`, which this bridge
/// has only with the entry's own key). Kimi's slug does not depend on that key: without it,
/// the slug the `kimi` entry would name (`JESSE_MODEL_KIMI_MODEL`, else its default), so the
/// cloud, which has its own key, runs the same model.
pub fn cloud_model(
    author: Author,
    entry: Option<String>,
    env: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    entry.or_else(|| match author {
        Author::Kimi => Some(
            env(crate::config::KIMI_MODEL_ENV)
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| crate::config::KIMI_DEFAULT_MODEL.to_string()),
        ),
        Author::Codex | Author::Claude | Author::Antigravity => None,
    })
}

/// A Codex author's launch material from its registry entry: the program, the slug and the
/// model arguments, logging in from the bridge's Codex login. An entry on its own provider
/// (an OpenAI kind model with a backend) is refused: its endpoint and key are not what this
/// author runs with, and running it on the login instead would run another model.
pub fn codex_launch(
    active: &crate::ActiveModel,
    codex_bin: &str,
    login_home: &str,
) -> Result<AuthorLaunch, String> {
    if crate::harness::codex_provider_args(active).is_some() {
        return Err(format!(
            "{} is on its own provider, and a Codex author runs on the bridge's Codex login only",
            active.id
        ));
    }
    Ok(AuthorLaunch {
        program: codex_bin.to_string(),
        model: active.env.as_ref().map(|(_, _, m)| m.clone()),
        args: crate::harness::codex_model_args(active),
        base_url: None,
        codex_login_home: Some(login_home.to_string()),
    })
}

/// The posture a Codex author runs at, from the run's `permission_mode`. A Claude run in
/// `bypassPermissions` asks nothing and has no sandbox, so neither does its Codex twin
/// (`danger-full-access`); any other mode gets the reviewer's `workspace-write` sandbox,
/// writable at the run directory and the repository's git directory, with the network on so it
/// can push. A `plan` run writes nothing, so its Codex twin runs in the reviewer's
/// `read-only` sandbox. `approval_policy = "never"` and the web search tool off, as for the
/// reviewer.
pub fn codex_posture_args(
    permission_mode: &str,
    run_dir: &Path,
    git_dir: Option<&Path>,
) -> Vec<String> {
    let mut a = Vec::new();
    let mut c = |s: String| {
        a.push("-c".to_string());
        a.push(s);
    };
    if permission_mode == "bypassPermissions" {
        c("sandbox_mode=\"danger-full-access\"".into());
    } else if permission_mode == "plan" {
        c("sandbox_mode=\"read-only\"".into());
    } else {
        c("sandbox_mode=\"workspace-write\"".into());
        let roots: Vec<String> = std::iter::once(run_dir)
            .chain(git_dir)
            .map(|p| format!("{:?}", p.to_string_lossy()))
            .collect();
        c(format!(
            "sandbox_workspace_write.writable_roots=[{}]",
            roots.join(",")
        ));
        c("sandbox_workspace_write.network_access=true".into());
    }
    c("approval_policy=\"never\"".into());
    c("tools.web_search=false".into());
    c("features.apps=false".into());
    a
}

/// The argv of one Codex author round, after the program: `exec` (or `exec resume <thread>`),
/// JSON events on stdout, the prompt on stdin, the run's own posture and model.
pub fn codex_args(
    launch: &AuthorLaunch,
    posture: &[String],
    worktree: &Path,
    resume: Option<&str>,
) -> Vec<String> {
    let mut a = vec!["-C".to_string(), worktree.to_string_lossy().into_owned()];
    a.extend_from_slice(posture);
    a.extend_from_slice(&launch.args);
    a.push("exec".into());
    if let Some(thread) = resume {
        a.push("resume".into());
        a.push("--json".into());
        a.push(thread.to_string());
    } else {
        a.push("--json".into());
    }
    a.push("-".into());
    a
}

/// The environment Kimi's Claude Code adds to the agent's: Fireworks' base URL, the key and the
/// model, for the main turn and its subagents, as the Kimi reviewer's child gets them.
pub fn kimi_env(launch: &AuthorLaunch, token: &str) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(u) = &launch.base_url {
        env.push(("ANTHROPIC_BASE_URL".to_string(), u.clone()));
    }
    env.push(("ANTHROPIC_AUTH_TOKEN".to_string(), token.to_string()));
    if let Some(m) = &launch.model {
        env.push(("ANTHROPIC_MODEL".to_string(), m.clone()));
        env.push(("CLAUDE_CODE_SUBAGENT_MODEL".to_string(), m.clone()));
    }
    env
}

/// The Codex thread a `codex exec --json` stream names (`thread.started`).
pub fn codex_thread_of(line: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("type").and_then(|t| t.as_str()) != Some("thread.started") {
        return None;
    }
    v.get("thread_id")
        .and_then(|t| t.as_str())
        .map(str::to_string)
}

/// The run's Codex home, seeded with a fresh copy of the bridge's Codex login (owner only), as
/// the reviewer's home is before each turn. A missing login is not an error here: Codex says
/// it is not logged in, which is the better signal.
pub fn seed_codex_home(run_dir: &Path, login_home: Option<&str>) -> std::io::Result<PathBuf> {
    let home = run_dir.join(CODEX_HOME_DIR);
    std::fs::create_dir_all(&home)?;
    // An earlier round's copy never stands in for a login that is gone.
    clear_codex_login(run_dir);
    if let Some(src) = login_home.map(|h| Path::new(h).join("auth.json")) {
        if src.is_file() {
            let dest = home.join("auth.json");
            std::fs::copy(&src, &dest)?;
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(home)
}

/// The run's copy of the Codex login, removed: after each round, so it exists only while
/// Codex runs, and before each seed.
pub fn clear_codex_login(run_dir: &Path) {
    let _ = std::fs::remove_file(run_dir.join(CODEX_HOME_DIR).join("auth.json"));
}

/// A later round with no session to resume (a Codex run with no thread, or a round whose author
/// changed, DJ57): the first prompt, what the last round reported, then the reply. The first
/// prompt's hold sentence ([`super::review::REVIEWED_RUN_SENTENCE`] or its local form) held
/// round 1 only. While the run is still held a round carries its own
/// ([`super::HostRuns::queue_round_with`]), so the hold is left out; once the review is
/// answered, `answered` is the run's finish ([`super::review::handoff_finish`]) and takes the
/// hold's place, unless the reply already ends with it (the hand off itself). So the new session
/// is told once while the run is held, and never again after.
pub fn fresh_round_text(
    prompt: &str,
    last_report: Option<&str>,
    reply: &str,
    answered: Option<&str>,
) -> String {
    let finish = answered.filter(|f| !reply.contains(f));
    let mut s = prompt.trim_end().to_string();
    // Only the generated section holds a hold: the task above it is left byte for byte, even
    // when it quotes one.
    let tail_at = s.rfind(super::GENERATED_HEADING).unwrap_or(0);
    let holds = [
        super::review::REVIEWED_RUN_SENTENCE,
        super::review::REVIEWED_RUN_SENTENCE_LOCAL,
    ];
    for hold in holds.iter().chain(super::review::LEGACY_HOLDS.iter()) {
        let needle = format!("\n\n{hold}");
        if let Some(i) = s[tail_at..].find(&needle).map(|i| i + tail_at) {
            let with = finish.map(|f| format!("\n\n{f}")).unwrap_or_default();
            s.replace_range(i..i + needle.len(), &with);
        }
    }
    if let Some(r) = last_report.filter(|r| !r.trim().is_empty()) {
        s.push_str("\n\n## What the previous round reported\n\n");
        s.push_str(r.trim_end());
    }
    s.push_str("\n\n## The next message\n\n");
    s.push_str(reply);
    s
}
