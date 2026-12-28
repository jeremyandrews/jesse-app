//! Merging the base early (DJ81): a run's branch takes in its base branch at the start of every
//! round, and again every few hours while one runs, so conflicts arrive small rather than all at
//! once in the land round.
//!
//! EVERY ROUND STARTS WITH THE MERGE. [`merge_base_first`] is the one sentence that says so: the
//! first words of a land round's text, and put ahead of every other round's by the one place that
//! queues them ([`HostRuns::queue_round_prepared`]) and by a capped cloud Job's continuation
//! ([`crate::devjob::cloud::continuation_prompt`]), never twice. A run's first round needs none:
//! its branch was just cut from the base.
//!
//! A LONG ROUND IS TOLD AGAIN. While a round runs, once `[devjob] merge_base_every_hours` have
//! passed since it started or since it was last told, and the base has commits the branch does
//! not, the watcher ([`HostRuns::start_merge_steers`]) sends the agent [`steer_text`] through the
//! mailbox a reply to a running run uses ([`super::mailbox`]), on the Studio and the cloud alike.
//! The message is kept on the record as any other ([`RunMessage::merge_base`]), noted in the
//! run's `runner.log`, and named in its report ([`steers_line`]).
//!
//! WHETHER THE BASE MOVED. The base's head is read from GitHub. On the Studio it is looked for in
//! the worktree's own history. A pod's clone cannot be read, so on the cloud it is looked for in
//! what the Job pushed: its checkpoints (`jesse/<slug>-wip`, whose parent is the agent's own
//! `HEAD`) and its branch. A Job that has pushed neither (its checkpoints fail, say) merged the
//! base when it started or was last told, so there it is whether the base has a commit since.
//!
//! NEVER for a `local/` repository (it has no remote), a land round (it merges first and is an
//! hour long), or an agent no message can reach mid round (a Codex run on the Studio, Gemini):
//! those merge at their next round's start.

use super::*;

/// The default `[devjob] merge_base_every_hours`.
pub const DEFAULT_MERGE_BASE_EVERY_HOURS: u64 = 3;
/// How often the watcher looks for rounds due the message, and so how long after a check that sent
/// nothing (the base had not moved, or could not be read) a run is checked again.
pub const MERGE_STEER_EVERY_MS: u64 = 10 * 60 * 1000;

const FIRST_OPEN: &str = "First run `git fetch origin` and merge `origin/";
const FIRST_CLOSE: &str = "` into this branch: never rebase, never force push.";

/// The base branch of a run: its repository's default branch, `main` until that is known.
pub fn base_of(r: &RunRecord) -> &str {
    r.default_branch.as_deref().unwrap_or("main")
}

/// The sentence every round starts with, exactly.
pub fn merge_base_first(base: &str) -> String {
    format!("{FIRST_OPEN}{base}{FIRST_CLOSE}")
}

/// A round text that already starts with [`merge_base_first`], of any base: the sentence, and
/// what follows it.
fn split_first(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix(FIRST_OPEN)?;
    let close = rest.find(FIRST_CLOSE)?;
    // A base is a branch name: a sentence that only opens the same way is not this one.
    if rest[..close].contains(|c: char| c.is_whitespace() || c == '`') {
        return None;
    }
    let (first, after) = text.split_at(FIRST_OPEN.len() + close + FIRST_CLOSE.len());
    Some((first, after.trim_start()))
}

/// `text` as a round is given it: [`merge_base_first`], then `head` (the messages carried into
/// the round) when there is any, then the text. A text that starts with the sentence keeps its
/// own, once.
pub fn with_merge_base_first(text: &str, base: &str, head: Option<&str>) -> String {
    let (first, rest) = match split_first(text) {
        Some((first, rest)) => (first.to_string(), rest),
        None => (merge_base_first(base), text),
    };
    match head {
        Some(h) => format!("{first}\n\n{h}\n\n{rest}"),
        None => format!("{first}\n\n{rest}"),
    }
}

/// `prompt` without the paragraph [`merge_base_first`] an earlier round put in it, for a prompt
/// that says it again.
pub fn without_merge_base_first(prompt: &str, base: &str) -> String {
    prompt.replace(&format!("\n\n{}\n\n", merge_base_first(base)), "\n\n")
}

/// What a running agent is told, exactly; `main_red` is the note a round gets while its base is
/// red ([`mainhealth::MainHealth::sentence`]).
pub fn steer_text(base: &str, main_red: Option<&str>) -> String {
    let text = format!(
        "`origin/{base}` has moved since this branch last merged it. Commit your work, then run \
         `git fetch origin` and merge `origin/{base}` into this branch: never rebase, never force \
         push. Resolve every conflict, keeping both this change's intent and what landed on \
         `{base}`. Regenerate generated files rather than merging them by hand. Run the tests \
         this change touches, commit, and carry on with the work you were doing. Do not push only \
         to deliver this merge."
    );
    match main_red {
        Some(note) => format!("{text}\n\n{note}"),
        None => text,
    }
}

/// Whether the current round of `r` is due the message at `now`: it runs on a repository with a
/// remote, is not a land round, is not being stopped, and `every_ms` have passed since it started
/// or was last told ([`last_merge_ms`]). One still waiting for the agent's next tool call is not
/// sent again. Whether the base moved is asked after this.
pub fn steer_due(r: &RunRecord, every_ms: u64, now: u64) -> bool {
    if every_ms == 0
        || r.status != RunStatus::Running
        || is_local_repo(&r.repo)
        || land::land_round_live_kind(r)
    {
        return false;
    }
    let Some(round) = r.round() else {
        return false;
    };
    if round.cancel_requested_at.is_some() {
        return false;
    }
    if r.messages.iter().any(|m| m.merge_base && m.waiting()) {
        return false;
    }
    last_merge_ms(r).is_some_and(|since| now.saturating_sub(since) >= every_ms)
}

/// When the current round of `r` was last told to merge its base: when it started, or its newest
/// message since. `None` before it starts.
fn last_merge_ms(r: &RunRecord) -> Option<u64> {
    let round = r.round()?;
    let started = ms_opt(&round.started_at)?;
    r.messages
        .iter()
        .filter(|m| m.merge_base && m.round == round.n)
        .filter_map(|m| ms_of(&m.queued_at))
        .chain([started])
        .max()
}

/// The report's line on when the run's agent was told to merge its base, over all its rounds (a
/// round whose review follows writes no report of its own); `None` when it never was.
pub fn steers_line(r: &RunRecord) -> Option<String> {
    let told: Vec<String> = r
        .messages
        .iter()
        .filter(|m| m.merge_base)
        .map(|m| {
            let how = match (m.carried_to_round, &m.delivered_at) {
                (Some(n), _) => format!("not read before the round ended; round {n} merges first"),
                (None, Some(at)) => format!("read {at}"),
                (None, None) => "not read".to_string(),
            };
            format!("round {} at {} ({how})", m.round, m.queued_at)
        })
        .collect();
    (!told.is_empty()).then(|| {
        format!(
            "Told to merge `origin/{}` while it ran: {}.",
            base_of(r),
            told.join("; ")
        )
    })
}

impl HostRuns {
    /// `[devjob] merge_base_every_hours`; 0 turns the message off.
    pub fn set_merge_base_every_hours(&self, hours: u64) {
        self.merge_base_every_hours
            .store(hours, std::sync::atomic::Ordering::Relaxed);
    }

    fn merge_base_every_ms(&self) -> u64 {
        self.merge_base_every_hours
            .load(std::sync::atomic::Ordering::Relaxed)
            .saturating_mul(60 * 60 * 1000)
    }

    /// Whether the run's base has commits its branch does not (see the module). Blocking: it
    /// asks GitHub.
    fn base_moved(&self, rec: &RunRecord) -> Result<bool, String> {
        let head = self.forge.branch_head(&rec.repo, base_of(rec))?;
        if !rec.on_cloud() {
            let worktree = self.settings.run_dir(&rec.run_id).join(WORKTREE_DIR);
            return git::head_contains(&worktree, &head).map(|has| !has);
        }
        let branch = format!("jesse/{}", crate::devjob::cloud::record_slug(rec));
        let mut pushed = false;
        for b in [format!("{branch}-wip"), branch] {
            match self.forge.branch_contains(&rec.repo, &b, &head)? {
                Some(true) => return Ok(false),
                Some(false) => pushed = true,
                None => {}
            }
        }
        if pushed {
            return Ok(true);
        }
        let since = last_merge_ms(rec).ok_or("its round has not started")?;
        self.forge
            .branch_moved_since(&rec.repo, base_of(rec), &rfc(since))
    }

    /// THE WATCHER'S STEP, once every [`MERGE_STEER_EVERY_MS`]: every running round due the message
    /// ([`steer_due`]) whose agent takes one gets a check on its own task
    /// ([`HostRuns::check_merge_steer`]). The pass never waits for one.
    pub async fn start_merge_steers(self: &Arc<Self>, now: u64) {
        let every = self.merge_base_every_ms();
        if every == 0 {
            return;
        }
        {
            // Before any record is read: a pass comes every few seconds, this need not.
            let mut s = lock(&self.merge_steers);
            if s.looked_at
                .is_some_and(|t| now.saturating_sub(t) < MERGE_STEER_EVERY_MS)
            {
                return;
            }
            s.looked_at = Some(now);
        }
        let this = self.clone();
        let due: Vec<RunRecord> = tokio::task::spawn_blocking(move || {
            this.runs()
                .into_iter()
                .map(|(_, r)| r)
                .filter(|r| steer_due(r, every, now) && this.takes_messages(r))
                .collect()
        })
        .await
        .unwrap_or_default();
        let mut s = lock(&self.merge_steers);
        s.checks.retain(|_, h| !h.is_finished());
        for r in due {
            if s.checks.contains_key(&r.run_id) {
                continue;
            }
            let this = self.clone();
            s.checks.insert(
                r.run_id.clone(),
                tokio::spawn(async move { this.check_merge_steer(r, every, now).await }),
            );
        }
    }

    /// Wait for every check in flight. For tests.
    #[cfg(test)]
    pub async fn merge_steers_settled(&self) {
        let checks: Vec<_> = lock(&self.merge_steers)
            .checks
            .drain()
            .map(|(_, h)| h)
            .collect();
        for h in checks {
            let _ = h.await;
        }
    }

    /// One check of one run: tell its agent when the base moved, and log what came of it. One
    /// that fails is tried again at the next look.
    async fn check_merge_steer(self: Arc<Self>, rec: RunRecord, every: u64, now: u64) {
        let run_id = rec.run_id.clone();
        if let Err(e) = self.tell_to_merge(rec, every, now).await {
            eprintln!(
                "jesse-bridge: hostrun {run_id}: its agent was not told to merge its base (trying \
                 again in {} minutes): {e}",
                MERGE_STEER_EVERY_MS / 60_000
            );
        }
    }

    /// Read whether the base of `rec` moved off the gate, then under the gate make the message
    /// only if the same round is still due it. A Studio run's is queued there, as a reply's is. A
    /// cloud run's goes on the record only once its ConfigMap has it: a send that fails leaves
    /// nothing behind, and a record that cannot be written means a second message, never none.
    async fn tell_to_merge(
        self: &Arc<Self>,
        rec: RunRecord,
        every: u64,
        now: u64,
    ) -> Result<(), String> {
        let this = self.clone();
        let began = self.sweep_clock();
        let made = tokio::task::spawn_blocking(move || {
            if !this.base_moved(&rec)? {
                return Ok(None);
            }
            let _gate = lock(&this.gate);
            let same_round = |c: &RunRecord| c.rounds.len() == rec.rounds.len();
            let Some(cur) = this
                .get(&rec.run_id)
                .filter(|c| same_round(c) && steer_due(c, every, now))
            else {
                return Ok(None);
            };
            // `now` is when the check began: a red record may have grown old while GitHub answered.
            let at = now + this.sweep_clock().saturating_sub(began);
            let text = steer_text(base_of(&cur), this.main_red_note(&cur.repo, at).as_deref());
            let msg = this.new_message(&cur, &text, true, now);
            if !cur.on_cloud() {
                let queued = this
                    .queue_message_locked(&cur, &msg)
                    .map_err(|e| e.message().to_string())?;
                if queued.is_none() {
                    return Ok(None);
                }
                this.note_told(&cur, &msg);
            }
            Ok::<_, String>(Some((cur, msg)))
        })
        .await
        .map_err(|e| format!("the check task failed: {e}"))??;
        let Some((cur, msg)) = made.filter(|(cur, _)| cur.on_cloud()) else {
            return Ok(());
        };
        self.steer_cloud(&cur, &msg).await?;
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            update_run(&this.settings.run_dir(&cur.run_id), |r| {
                let mut m = msg.clone();
                // Its round ended meanwhile: the next one started with the merge.
                let n = r.rounds.len();
                m.carried_to_round = (n != cur.rounds.len()).then_some(n as u32);
                r.messages.push(m);
            })?;
            this.note_told(&cur, &msg);
            Ok(())
        })
        .await
        .map_err(|e| format!("the record task failed: {e}"))?
    }

    /// Say in the bridge's log and the run's own `runner.log` that its agent was told.
    fn note_told(&self, r: &RunRecord, m: &RunMessage) {
        let line = format!(
            "round {}: told the agent to merge origin/{} (message {})",
            m.round,
            base_of(r),
            m.id
        );
        eprintln!("jesse-bridge: hostrun {} {line}", r.run_id);
        note_in_runner_log(
            &self.settings.run_dir(&r.run_id),
            &format!("{} jesse-bridge: {line}", m.queued_at),
        );
    }
}

/// The watcher's step ([`HostRuns::start_merge_steers`]): when it last looked, and each run's
/// check in flight. Not run state: a restart looks again.
#[derive(Default)]
pub(super) struct MergeSteers {
    looked_at: Option<u64>,
    checks: HashMap<String, tokio::task::JoinHandle<()>>,
}

/// Add `line` to the run's own `runner.log`, which its runner appends to as well.
fn note_in_runner_log(dir: &Path, line: &str) {
    use std::io::Write as _;
    let wrote = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(RUNNER_LOG))
        .and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
    if let Err(e) = wrote {
        eprintln!(
            "jesse-bridge: hostrun could not write {}: {e}",
            dir.join(RUNNER_LOG).display()
        );
    }
}
