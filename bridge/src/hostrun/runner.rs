//! **THE RUNNER** — `jesse-runner <run dir>`, started by launchd as the run's own job.
//!
//! It runs one round of the agent: `claude -p` in the run's worktree, its own process group,
//! the prompt (round 1) or the reply (later rounds) on stdin, every stream event appended to
//! `stream.jsonl`. It has **no timeout**. When the agent exits it writes `exit.json` and boots its
//! own launchd label out. The environment is an allowlist ([`super::ENV_ALLOWLIST`]), so no
//! bridge secret reaches the agent, plus the repository's `env_file` when the run records one:
//! the runner reads it at each round and hands its variables to the agent and nothing else.
//! The agent also gets `JESSE_RUN_MAILBOX`, and its settings file a `PostToolUse` hook that hands
//! it Jeremy's messages after each tool call ([`super::mailbox`]).

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::Path;
use std::process::{Command, Stdio};

use super::author::{
    codex_args, codex_posture_args, codex_thread_of, kimi_env, seed_codex_home, Author,
    AUTHOR_TOKEN_ENV, CODEX_HOME_DIR,
};
use super::disk::{CARGO_TARGET_DIR_ENV, RUN_TMP_DIR, TMPDIR_ENV};
use super::{
    mailbox, now_ms, read_env_file, read_run, rfc, update_run, write_exit, ExitInfo, Round,
    RunRecord, ENV_ALLOWLIST, PROMPT_MD, REPORT_MD, STREAM, TARGET_DIR, WORKTREE_DIR,
};

/// `last_event_at` is written at most this often.
const EVENT_WRITE_MS: u64 = 1000;

/// The runner's own variable (never the agent's) naming `<state_dir>/attribution`, set by the
/// bridge in the run's launchd job.
pub const ATTRIBUTION_ENV: &str = "JESSE_ATTRIBUTION_DIR";

/// The argv the agent runs with, after the program.
pub fn claude_args(rec: &RunRecord, first_round: bool, session: &str) -> Vec<String> {
    claude_args_with(rec, first_round, session, None)
}

/// [`claude_args`], with the bridge's attribution settings file (`--settings`) when there is
/// one: Claude Code's own attribution off and the hook-skipping git spellings denied.
pub fn claude_args_with(
    rec: &RunRecord,
    first_round: bool,
    session: &str,
    settings: Option<&Path>,
) -> Vec<String> {
    let mut a = vec![
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
    ];
    if first_round {
        a.push("--session-id".into());
    } else {
        a.push("--resume".into());
    }
    a.push(session.to_string());
    a.push("--permission-mode".into());
    a.push(rec.permission_mode.clone());
    if let Some(m) = &rec.model {
        a.push("--model".into());
        a.push(m.clone());
    }
    if let Some(s) = settings {
        a.push("--settings".into());
        a.push(s.to_string_lossy().into_owned());
    }
    a
}

/// `env` with the variables that point its `git` at the bridge's hooks appended, after any
/// `GIT_CONFIG_*` it already carries (from the repository's env file, say). Unchanged without
/// a hooks directory.
pub fn with_attribution(
    mut env: Vec<(String, String)>,
    hooks: Option<&Path>,
) -> Vec<(String, String)> {
    if let Some(h) = hooks {
        let add = crate::attribution::git_env(
            |k| {
                env.iter()
                    .rev()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| v.clone())
            },
            h,
        );
        env.extend(add);
    }
    env
}

/// The environment the agent gets: the allowlist from the runner's own environment, plus the
/// run's three.
pub fn agent_env(
    dir: &Path,
    run_id: &str,
    from: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    agent_env_with(dir, run_id, from, Vec::new())
}

/// [`agent_env`] with the repository's env file variables after the allowlist, so they may
/// override it; the run's own three come last and are never overridden.
pub fn agent_env_with(
    dir: &Path,
    run_id: &str,
    from: impl Fn(&str) -> Option<String>,
    env_file: Vec<(String, String)>,
) -> Vec<(String, String)> {
    agent_env_for(dir, run_id, from, env_file, &BTreeMap::new())
}

/// The run's one build folder and one temp folder: `<run dir>/target` and `<run dir>/tmp`, unless
/// the run record (from the draft's front matter, `run_env`) or the repository's env file sets
/// [`CARGO_TARGET_DIR_ENV`] or [`TMPDIR_ENV`]; the record wins over the file.
pub fn build_dirs(
    dir: &Path,
    env_file: &[(String, String)],
    run_env: &BTreeMap<String, String>,
) -> [(String, String); 2] {
    let pick = |k: &str, default: std::path::PathBuf| {
        run_env
            .get(k)
            .cloned()
            .or_else(|| {
                env_file
                    .iter()
                    .rev()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| v.clone())
            })
            .unwrap_or_else(|| default.to_string_lossy().into_owned())
    };
    [
        (
            CARGO_TARGET_DIR_ENV.to_string(),
            pick(CARGO_TARGET_DIR_ENV, dir.join(TARGET_DIR)),
        ),
        (
            TMPDIR_ENV.to_string(),
            pick(TMPDIR_ENV, dir.join(RUN_TMP_DIR)),
        ),
    ]
}

/// [`agent_env_with`], and the run record's own variables (`run_env`): the build and temp
/// folders of [`build_dirs`] replace the runner's own `TMPDIR` and anything the env file set
/// for them.
pub fn agent_env_for(
    dir: &Path,
    run_id: &str,
    from: impl Fn(&str) -> Option<String>,
    env_file: Vec<(String, String)>,
    run_env: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let dirs = build_dirs(dir, &env_file, run_env);
    let mut env: Vec<(String, String)> = ENV_ALLOWLIST
        .iter()
        .filter_map(|k| from(k).map(|v| (k.to_string(), v)))
        .collect();
    env.extend(env_file);
    env.retain(|(k, _)| k != CARGO_TARGET_DIR_ENV && k != TMPDIR_ENV);
    env.push(("JESSE_RUN_ID".into(), run_id.to_string()));
    env.push((
        "JESSE_RUN_REPORT".into(),
        dir.join(REPORT_MD).to_string_lossy().into_owned(),
    ));
    env.extend(dirs);
    // Where the steer hook finds Jeremy's messages to the running run ([`mailbox`]).
    env.push((
        mailbox::MAILBOX_ENV.into(),
        dir.join(mailbox::MAILBOX_DIR)
            .to_string_lossy()
            .into_owned(),
    ));
    env
}

/// The longest one shell command of a Claude Code author (Claude or Kimi) may run, in ms: 24
/// hours. Claude Code stops a command at 10 minutes unless `BASH_MAX_TIMEOUT_MS` raises it, and
/// a Studio run has no wall clock limit of its own, so a long `cargo clippy` or test suite is
/// never stopped while it still works (DJ68). A quiet run is reported (`stalled_since`), never
/// killed.
pub const COMMAND_MAX_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;
/// The limit of a command whose call names none, in ms: 60 minutes.
pub const COMMAND_DEFAULT_TIMEOUT_MS: u64 = 60 * 60 * 1000;

/// One round's environment: [`agent_env_for`]'s, then for a Claude Code author (Claude or
/// Kimi) `BASH_MAX_TIMEOUT_MS` and `BASH_DEFAULT_TIMEOUT_MS` ([`COMMAND_MAX_TIMEOUT_MS`],
/// [`COMMAND_DEFAULT_TIMEOUT_MS`]) unless the repository's env file already sets
/// them, then the author's own variables. Codex names each command's timeout itself and has no
/// ceiling to raise, so it gets neither.
pub fn round_env(
    author: Author,
    mut env: Vec<(String, String)>,
    author_env: Vec<(String, String)>,
) -> Vec<(String, String)> {
    if matches!(author, Author::Claude | Author::Kimi) {
        for (k, v) in [
            ("BASH_MAX_TIMEOUT_MS", COMMAND_MAX_TIMEOUT_MS),
            ("BASH_DEFAULT_TIMEOUT_MS", COMMAND_DEFAULT_TIMEOUT_MS),
        ] {
            if !env.iter().any(|(n, _)| n == k) {
                env.push((k.to_string(), v.to_string()));
            }
        }
    }
    env.extend(author_env);
    env
}

/// The run's own settings file, beside `run.json`: what `--settings` names.
pub const AGENT_SETTINGS: &str = "agent-settings.json";

/// `jesse-hook`, beside the running binary (`~/.local/bin/jesse-runner` and
/// `~/.local/bin/jesse-hook` deploy together).
pub fn sibling_hook() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let hook = exe.parent()?.join("jesse-hook");
    hook.is_file().then_some(hook)
}

/// The settings the agent runs with: the attribution settings when the bridge handed the runner
/// its attribution directory, and the steer hook ([`steer_hook`]) when `jesse-hook` is there.
/// `None` with neither.
pub fn agent_settings(attribution: bool, hook: Option<&Path>) -> Option<serde_json::Value> {
    if !attribution && hook.is_none() {
        return None;
    }
    let mut doc = if attribution {
        crate::attribution::settings_value()
    } else {
        serde_json::json!({})
    };
    if let Some(h) = hook {
        doc["hooks"] = steer_hook(h);
    }
    Some(doc)
}

/// The `PostToolUse` hook that hands the agent its messages after every tool call:
/// `jesse-hook steer`, matching every tool. It reads the mailbox the agent's environment names,
/// so one settings file serves every round.
pub fn steer_hook(hook: &Path) -> serde_json::Value {
    serde_json::json!({
        "PostToolUse": [{
            "matcher": "*",
            "hooks": [{
                "type": "command",
                "command": format!("{} steer --harness claude-code", shell_quote(&hook.to_string_lossy())),
            }],
        }],
    })
}

/// The desk command: take the session over in Terminal.
pub fn desk_command(dir: &Path, claude: &str, session: &str) -> String {
    format!(
        "cd {} && {claude} --resume {session}",
        shell_quote(&dir.join(WORKTREE_DIR).to_string_lossy())
    )
}

/// The desk command of a Codex run: take its thread over in Terminal, in its own home.
pub fn codex_desk_command(dir: &Path, codex: &str, thread: &str) -> String {
    format!(
        "cd {} && CODEX_HOME={} {codex} resume {thread}",
        shell_quote(&dir.join(WORKTREE_DIR).to_string_lossy()),
        shell_quote(&dir.join(CODEX_HOME_DIR).to_string_lossy())
    )
}

/// The repository's shared git directory, which a worktree's commits write to.
fn git_common_dir(worktree: &Path) -> Option<std::path::PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
}

fn shell_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Run the current round of the run in `dir`. Returns the process exit code for the runner.
pub fn run(dir: &Path, bootout: bool) -> i32 {
    match run_round(dir) {
        Ok(exit) => {
            eprintln!(
                "jesse-runner: round {} ended: code {:?} signal {:?}",
                exit.round, exit.code, exit.signal
            );
            if bootout {
                if let Ok(rec) = read_run(dir) {
                    boot_out_self(&rec);
                }
            }
            0
        }
        Err(e) => {
            eprintln!("jesse-runner: {e}");
            // Still leave an exit behind, so the watcher reports the round rather than calling
            // it interrupted.
            if let Ok(rec) = read_run(dir) {
                let round = rec.round().map(|r| r.n).unwrap_or(1);
                if !dir.join(REPORT_MD).exists() {
                    let _ = std::fs::write(
                        dir.join(REPORT_MD),
                        format!("The runner could not run the agent: {e}\n"),
                    );
                }
                let _ = write_exit(
                    dir,
                    &ExitInfo {
                        round,
                        code: Some(-1),
                        signal: None,
                        ended_at: rfc(now_ms()),
                    },
                );
                if bootout {
                    boot_out_self(&rec);
                }
            }
            1
        }
    }
}

/// Boot out the runner's own launchd label: the one the bridge recorded, which launchd also
/// hands the runner as `XPC_SERVICE_NAME`.
fn boot_out_self(rec: &RunRecord) {
    let Some(label) = rec
        .label
        .clone()
        .or_else(|| std::env::var("XPC_SERVICE_NAME").ok())
        .filter(|l| l.ends_with(&format!(".{}", rec.run_id)))
    else {
        return;
    };
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let _ = Command::new("/bin/launchctl")
        .arg("bootout")
        .arg(format!("gui/{uid}/{label}"))
        .status();
}

/// Whether `rec`'s next round starts a new agent session rather than resuming one: the
/// run has none yet, at its first round or because its author changed at this one (DJ57), and
/// no session or thread of another agent is ever resumed.
pub fn new_session(rec: &RunRecord) -> bool {
    rec.session_id.is_none()
}

/// The text round `round` of the run in `dir` is given on stdin: `prompt.md` for round 1, the
/// round's own text after it, and for a later round with no session to resume (a Codex run
/// with no thread, or a round whose author changed, DJ57) the first prompt, what the last
/// round reported and the round's text ([`super::author::fresh_round_text`]), the hold swapped
/// for the run's finish once its review is answered.
pub fn round_input(dir: &Path, rec: &RunRecord, round: &Round) -> Result<String, String> {
    let text = round_text(dir, rec, round)?;
    // What the round was told of its repository's red `main` when it started (DJ77).
    Ok(match &round.main_red_note {
        Some(note) => with_main_red_note(&text, note),
        None => text,
    })
}

/// `text` with the red `main` sentence after it, once.
pub fn with_main_red_note(text: &str, note: &str) -> String {
    if text.contains(note) {
        return text.to_string();
    }
    format!("{}\n\n{note}\n", text.trim_end())
}

fn round_text(dir: &Path, rec: &RunRecord, round: &Round) -> Result<String, String> {
    Ok(match &round.text {
        // No session to resume: a new one, given the first prompt and what the last round
        // reported.
        Some(t) if round.n > 1 && rec.session_id.is_none() => {
            let prompt = std::fs::read_to_string(dir.join(PROMPT_MD))
                .map_err(|e| format!("could not read prompt.md: {e}"))?;
            let last =
                std::fs::read_to_string(dir.join(format!("report-r{}.md", round.n - 1))).ok();
            // A run whose review is answered is told its finish in the hold's place.
            let answered =
                (!rec.reviewer_ids().is_empty() && rec.start_review_handed_off()).then(|| {
                    super::review::handoff_finish(rec.merges, super::is_local_repo(&rec.repo))
                });
            super::author::fresh_round_text(&prompt, last.as_deref(), t, answered)
        }
        Some(t) if round.n > 1 => t.clone(),
        _ => std::fs::read_to_string(dir.join(PROMPT_MD))
            .map_err(|e| format!("could not read prompt.md: {e}"))?,
    })
}

fn run_round(dir: &Path) -> Result<ExitInfo, String> {
    let rec = read_run(dir)?;
    let round = rec
        .round()
        .cloned()
        .ok_or_else(|| "run.json has no round".to_string())?;
    let author = rec.author();
    let codex = author == Author::Codex;
    let antigravity = author == Author::Antigravity;
    // These two name their own session, on their stream.
    let names_itself = codex || antigravity;
    let first = new_session(&rec);
    // Claude Code (Claude or Kimi) is told its session id; Codex and Antigravity name their own on
    // their stream, read below.
    let session = match (&rec.session_id, names_itself) {
        (Some(s), _) => Some(s.clone()),
        (None, true) => None,
        (None, false) => {
            let s = uuid::Uuid::new_v4().to_string();
            // Kimi's session needs its key to be taken over, so it gets no desk command.
            let desk = (author == Author::Claude).then(|| desk_command(dir, &rec.claude, &s));
            let s2 = s.clone();
            update_run(dir, |r| {
                r.session_id = Some(s2.clone());
                r.desk_command = desk.clone();
            })?;
            Some(s)
        }
    };
    let input = round_input(dir, &rec, &round)?;
    let worktree = dir.join(WORKTREE_DIR);
    if !worktree.is_dir() {
        return Err(format!("the worktree {} is missing", worktree.display()));
    }
    let file_env = match &rec.env_file {
        Some(p) => read_env_file(Path::new(p))?,
        None => Vec::new(),
    };
    // NO AI ATTRIBUTION: the hooks and settings, rewritten from this binary before the round,
    // so a run never meets a copy someone edited. A runner that cannot write them does not
    // run the agent: pointed at a missing hooks directory, git would run no hook at all.
    let attribution = std::env::var(ATTRIBUTION_ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    if let Some(a) = &attribution {
        crate::attribution::install_root(a).map_err(|e| {
            format!(
                "could not write the attribution hooks under {}: {e}",
                a.display()
            )
        })?;
    }
    // The run's own settings file: the attribution settings, and the steer hook that hands the
    // agent Jeremy's messages after each tool call. Rewritten every round, like the hooks.
    // Claude Code's own: Codex and Antigravity read no such file, and their git still runs the
    // hooks.
    let settings = match agent_settings(attribution.is_some(), sibling_hook().as_deref()) {
        Some(doc) if !names_itself => {
            let path = dir.join(AGENT_SETTINGS);
            let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
            crate::write_atomic(&path, &bytes)
                .map_err(|e| format!("could not write {}: {e}", path.display()))?;
            std::fs::create_dir_all(dir.join(mailbox::MAILBOX_DIR))
                .map_err(|e| format!("could not create the mailbox: {e}"))?;
            Some(path)
        }
        _ => None,
    };
    let hooks = attribution
        .as_ref()
        .map(|a| a.join(crate::attribution::HOOKS_DIR));
    // An Antigravity author's hold on the key, let go when the round ends.
    let mut lease = None;
    let (program, args, extra_env) = match author {
        Author::Claude => (
            rec.claude.clone(),
            claude_args_with(
                &rec,
                first,
                session.as_deref().unwrap_or(""),
                settings.as_deref(),
            ),
            Vec::new(),
        ),
        Author::Kimi => {
            let launch = rec
                .author_launch
                .clone()
                .ok_or_else(|| "the run records no Kimi launch".to_string())?;
            let token = std::env::var(AUTHOR_TOKEN_ENV)
                .ok()
                .filter(|t| !t.is_empty())
                .ok_or_else(|| "the bridge handed this round no Kimi key".to_string())?;
            // The model is Kimi's, from the environment; the draft's Claude model does not
            // apply.
            let kimi = RunRecord {
                model: None,
                ..rec.clone()
            };
            (
                launch.program.clone(),
                claude_args_with(
                    &kimi,
                    first,
                    session.as_deref().unwrap_or(""),
                    settings.as_deref(),
                ),
                kimi_env(&launch, &token),
            )
        }
        Author::Codex => {
            let launch = rec
                .author_launch
                .clone()
                .ok_or_else(|| "the run records no Codex launch".to_string())?;
            let home = seed_codex_home(dir, launch.codex_login_home.as_deref())
                .map_err(|e| format!("could not prepare the Codex home: {e}"))?;
            let git_dir = git_common_dir(&worktree);
            let posture = codex_posture_args(&rec.permission_mode, dir, git_dir.as_deref());
            (
                launch.program.clone(),
                codex_args(&launch, &posture, &worktree, session.as_deref()),
                vec![(
                    "CODEX_HOME".to_string(),
                    home.to_string_lossy().into_owned(),
                )],
            )
        }
        Author::Antigravity => {
            let launch = rec
                .author_launch
                .clone()
                .ok_or_else(|| "the run records no Antigravity launch".to_string())?;
            let key = std::env::var(AUTHOR_TOKEN_ENV)
                .ok()
                .filter(|t| !t.is_empty())
                .ok_or_else(|| "the bridge handed this round no Gemini API key".to_string())?;
            let (Some(slug), Some(origin)) = (&launch.model, &launch.base_url) else {
                return Err("the run's Antigravity launch names no model or backend".into());
            };
            let user_home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
            let builds: Vec<std::path::PathBuf> = build_dirs(dir, &file_env, &rec.agent_env)
                .into_iter()
                .map(|(_, v)| v.into())
                .collect();
            let round = crate::antigravity_author(&crate::AntigravityAuthor {
                run_dir: dir,
                worktree: &worktree,
                git_dir: git_common_dir(&worktree).as_deref(),
                build_dirs: &builds,
                user_home: Path::new(&user_home),
                permission_mode: &rec.permission_mode,
                origin,
                slug,
                key: &key,
                effort: launch.args.first().map(String::as_str),
                hook: sibling_hook().as_deref(),
                conversation: session.as_deref(),
            })?;
            lease = Some(round.lease);
            (launch.program.clone(), round.args, round.env)
        }
    };
    let input = match author {
        Author::Antigravity => crate::antigravity_input(&input),
        _ => input,
    };
    eprintln!(
        "jesse-runner: {} round {}: {} {}",
        rec.run_id,
        round.n,
        program,
        args.join(" ")
    );
    // The run's one temp folder exists before the agent is pointed at it.
    for (k, v) in build_dirs(dir, &file_env, &rec.agent_env) {
        if k == TMPDIR_ENV {
            std::fs::create_dir_all(&v).map_err(|e| format!("could not create {v}: {e}"))?;
        }
    }
    let env = round_env(
        author,
        agent_env_for(
            dir,
            &rec.run_id,
            |k| std::env::var(k).ok(),
            file_env,
            &rec.agent_env,
        ),
        extra_env,
    );
    let mut cmd = Command::new(&program);
    cmd.args(&args)
        .current_dir(&worktree)
        .env_clear()
        .envs(with_attribution(env, hooks.as_deref()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .process_group(0);
    let mut child = cmd.spawn().map_err(|e| {
        if codex {
            super::author::clear_codex_login(dir);
        }
        format!("could not start {program}: {e}")
    })?;
    let pgid = child.id() as i32;
    update_run(dir, |r| r.pgid = Some(pgid))?;
    // On its own thread, so a large prompt can never deadlock against the stream.
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let mut stream = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(STREAM))
        .map_err(|e| format!("could not open stream.jsonl: {e}"))?;
    let mut last_write = 0u64;
    let mut pending = false;
    let mut thread_unknown = session.is_none();
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).split(b'\n') {
            let Ok(mut line) = line else {
                break;
            };
            // Codex names its thread on the stream: the session later rounds resume.
            if codex && thread_unknown {
                if let Some(t) = codex_thread_of(&String::from_utf8_lossy(&line)) {
                    let desk = codex_desk_command(dir, &program, &t);
                    let _ = update_run(dir, |r| {
                        r.session_id = Some(t.clone());
                        r.desk_command = Some(desk.clone());
                    });
                    thread_unknown = false;
                }
            }
            if antigravity && thread_unknown {
                let named = crate::antigravity_conversation_of(&String::from_utf8_lossy(&line));
                if let Some(id) = named {
                    // No desk command: like Kimi's, its session needs its key to be taken over.
                    let _ = update_run(dir, |r| {
                        r.session_id = Some(id.clone());
                        r.desk_command = None;
                    });
                    thread_unknown = false;
                }
            }
            line.push(b'\n');
            let _ = stream.write_all(&line);
            let _ = stream.flush();
            pending = true;
            let now = now_ms();
            if now.saturating_sub(last_write) >= EVENT_WRITE_MS {
                let at = rfc(now);
                let _ = update_run(dir, |r| r.last_event_at = Some(at.clone()));
                last_write = now;
                pending = false;
            }
        }
    }
    let status = child.wait();
    drop(lease.take());
    // The Codex login copy lives only while Codex runs.
    if codex {
        super::author::clear_codex_login(dir);
    }
    let status = status.map_err(|e| format!("could not wait for the agent: {e}"))?;
    let ended = now_ms();
    if pending {
        let at = rfc(ended);
        let _ = update_run(dir, |r| r.last_event_at = Some(at.clone()));
    }
    let exit = ExitInfo {
        round: round.n,
        code: status.code(),
        signal: status.signal(),
        ended_at: rfc(ended),
    };
    write_exit(dir, &exit)?;
    Ok(exit)
}
