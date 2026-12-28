//! **MAIN HEALTH** (DJ77): a red `main` holds runs at CI instead of burning their rounds.
//!
//! Root cause it answers: the scheduler and the land step treated every red pull request as the
//! run's own failure. With `main` itself red, every land round tried to fix breakage the run did
//! not cause (often up to [`super::land::LAND_ROUND_CAP`] rounds in a row), every normal round
//! saw red CI with no word that `main` was red too, and the queue kept starting work that would
//! hit the same failure.
//!
//! 1. **Tracked per repository.** For every repository with a queued, running, reviewing or landing
//!    run, and every one whose record is red or names a [`MainHealth::pending_head`] (DJ85), the
//!    watcher reads the check runs of the head of its default branch on the land check's cadence
//!    ([`MAIN_CHECK_EVERY_MS`], [`super::land::LAND_CHECK_EVERY_MS`]) through
//!    [`super::sys::Forge::commit_ci`]: green or red, the failing checks, and the tests and files
//!    their output summary or annotations name. A head whose CI is still pending keeps the last
//!    known state ([`next_health`]); one that cannot be read counts as green, as before. The
//!    state is kept in `main-health.json` under the runs root, so a restart keeps it.
//! 2. **Inherited red waits at landing.** A pull request whose CI is red only on checks that are
//!    also failing on `main` ([`inherited`]) waits with `main red: <checks>` rather than getting a
//!    land round; such a wait never counts toward the cap. Once `main` is green on those checks,
//!    the held pull request gets its land round at the next check, whatever the red wait says.
//! 3. **A round may stop on it.** While `main` is red, every round's prompt says so
//!    ([`MainHealth::sentence`]); a report with a line starting [`BLOCKED_PREFIX`] makes the run
//!    wait queued (`waiting_for` `main red <repo>`, not Needs me, no alert) with its next round
//!    ([`AUTO_MAIN_GREEN`]) ready, which starts by itself once `main` is green on those checks.
//! 4. **The queue avoids known red.** Within one priority, a queued run whose text names a failing
//!    test or its file goes behind the others, and one that names the fix goes ahead ([`rank`]).
//!
//! AN OLD RED RECORD IS NO EVIDENCE (DJ85). Only a repository with a live run was read, so a record
//! left red as its last run ended stayed red for good, and the next round there was told so. Now it
//! is read until it is green with nothing pending, and what acts on a red `main` asks
//! [`MainHealth::red_now`] or reads it afresh. Age alone never lets a held run go.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::sys::{CiVerdict, CommitCi, FailingCheck};
use super::*;

/// How often the tracker reads one repository's `main`: the land check's cadence.
pub const MAIN_CHECK_EVERY_MS: u64 = super::land::LAND_CHECK_EVERY_MS;
/// The oldest a red record may be and still say that `main` is red now ([`MainHealth::red_now`]).
pub const RED_RECORD_MAX_AGE_MS: u64 = 3 * MAIN_CHECK_EVERY_MS;
/// The file under the runs root the tracker keeps its state in.
pub const MAIN_HEALTH_FILE: &str = "main-health.json";
/// The line a round's report ends with when its only failures are `main`'s.
pub const BLOCKED_PREFIX: &str = "Blocked by main red:";
/// `waiting_for` of a run held for a red `main`: this, then the repository.
pub const WAITING_MAIN_RED: &str = "main red";
/// The round queued for a run a red `main` holds, which starts once `main` is green.
pub const AUTO_MAIN_GREEN: &str = "main-green";
/// Failing checks the round prompt's sentence names; the rest are counted.
pub const SENTENCE_MAX_CHECKS: usize = 8;
/// Failing tests of one check the sentence names; the rest are counted.
pub const SENTENCE_MAX_TESTS: usize = 5;

/// The `waiting_for` of a run of `repo` held for its red `main`.
pub fn waiting_main_red(repo: &str) -> String {
    format!("{WAITING_MAIN_RED} {repo}")
}

/// What the tracker knows of one repository's default branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainHealth {
    /// `owner/name`, as the runs name it.
    pub repo: String,
    /// The default branch read (`main`).
    pub branch: String,
    /// The newest head whose CI concluded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// A required or always run check failed on [`Self::head`].
    pub red: bool,
    /// The checks that failed there, with the tests and files they name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failing: Vec<FailingCheck>,
    /// Since when it has been red (RFC 3339): the first read that found it so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// A newer head whose CI has not concluded yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_head: Option<String>,
    /// When the tracker last read it (RFC 3339).
    #[serde(default)]
    pub checked_at: String,
    /// The open pull request that fixes it (DJ87, [`super::knownred`]; this and what follows only
    /// on a listed repository).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<super::knownred::FixPull>,
    /// Which failure it is red on: when that one was first seen. Kept through a read that failed;
    /// cleared by a green head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The [`Self::failure`] a CI pause was already started for: one each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_failure: Option<String>,
    /// The CI pause under way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<super::knownred::CiPause>,
    /// The workflow runs a pause cancelled, each until its rerun has finished.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<super::knownred::HeldCi>,
}

impl MainHealth {
    /// THE AGE TEST (DJ85): red, and read at most [`RED_RECORD_MAX_AGE_MS`] before `now`. An older
    /// red record, or one that does not say when it was read, is no evidence that `main` is red
    /// now. It is not evidence of green either: no held run is let go on it.
    pub fn red_now(&self, now: u64) -> bool {
        self.red && self.read_lately(now)
    }

    /// Whether it was read at most [`RED_RECORD_MAX_AGE_MS`] before `now`.
    fn read_lately(&self, now: u64) -> bool {
        ms_of(&self.checked_at).is_some_and(|t| now.saturating_sub(t) <= RED_RECORD_MAX_AGE_MS)
    }

    /// The failing checks' names.
    pub fn failing_checks(&self) -> Vec<String> {
        if !self.red {
            return Vec::new();
        }
        self.failing.iter().map(|f| f.name.clone()).collect()
    }

    /// Every failing test the failing checks name.
    pub fn failing_tests(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in self
            .failing
            .iter()
            .filter(|_| self.red)
            .flat_map(|f| &f.tests)
        {
            if !out.contains(t) {
                out.push(t.clone());
            }
        }
        out
    }

    /// Every file the failing checks' annotations name.
    pub fn failing_files(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in self
            .failing
            .iter()
            .filter(|_| self.red)
            .flat_map(|f| &f.files)
        {
            if !out.contains(t) {
                out.push(t.clone());
            }
        }
        out
    }

    /// Whether `main` is red on any of `names`, each a check's name or a test's.
    pub fn red_on_any(&self, names: &[String]) -> bool {
        self.red
            && names.iter().any(|n| {
                self.failing
                    .iter()
                    .any(|f| f.name == *n || f.tests.iter().any(|t| t == n))
            })
    }

    /// What the round prompt says while it is red (DJ77), one sentence; `None` while green.
    pub fn sentence(&self) -> Option<String> {
        if !self.red || self.failing.is_empty() {
            return None;
        }
        // Names are cleaned where they are read ([`super::sys::clean_name`]); the lists are cut
        // here so a broken CI run can never make the sentence long.
        let quoted = |v: &[String], max: usize| {
            let mut out: Vec<String> = v
                .iter()
                .take(max)
                .map(|t| format!("`{}`", super::sys::clean_name(t)))
                .collect();
            if v.len() > max {
                out.push(format!("and {} more", v.len() - max));
            }
            out.join(", ")
        };
        let on = self
            .failing
            .iter()
            .take(SENTENCE_MAX_CHECKS)
            .map(|f| {
                let name = format!("`{}`", super::sys::clean_name(&f.name));
                if f.tests.is_empty() {
                    name
                } else {
                    format!("{name} (tests {})", quoted(&f.tests, SENTENCE_MAX_TESTS))
                }
            })
            .chain((self.failing.len() > SENTENCE_MAX_CHECKS).then(|| {
                format!(
                    "and {} more checks",
                    self.failing.len() - SENTENCE_MAX_CHECKS
                )
            }))
            .collect::<Vec<_>>()
            .join(", ");
        let since = self.since.as_deref().unwrap_or(&self.checked_at);
        Some(format!(
            "`{branch}` is currently red on {on} since {since}; if your pull request's only CI \
             failures are these, do not fix them in this branch: commit, push, end the report with \
             the line `{BLOCKED_PREFIX} <checks>` naming those of these checks that fail on your \
             pull request, and stop.",
            branch = super::sys::clean_name(&self.branch),
        ))
    }

    /// The block `devjob_list` serves for it.
    pub fn json(&self) -> Value {
        json!({
            "branch": self.branch,
            "head": self.head,
            "state": if self.red { "red" } else { "green" },
            "failing_checks": self.failing_checks(),
            "failing_tests": self.failing_tests(),
            "since": self.since,
            "pending_head": self.pending_head,
            "checked_at": self.checked_at,
        })
    }
}

/// THE TRACKER'S RULE for one read of `repo`'s `branch` at head `head`: `ci` is what its check
/// runs said, `Err` when they could not be read. Red names its failing checks and keeps the
/// `since` of a red before it; green clears them; a head still pending (or with no check yet)
/// keeps the last known state and notes the head; a read that failed counts as green.
pub fn next_health(
    prev: Option<&MainHealth>,
    repo: &str,
    branch: &str,
    head: &str,
    ci: Result<CommitCi, String>,
    now: &str,
) -> MainHealth {
    let base = MainHealth {
        repo: repo.to_string(),
        branch: branch.to_string(),
        checked_at: now.to_string(),
        ..MainHealth::default()
    };
    match ci {
        Ok(c) if c.verdict == CiVerdict::Red => MainHealth {
            head: Some(head.to_string()),
            red: true,
            failing: c.failing,
            since: prev
                .filter(|p| p.red)
                .and_then(|p| p.since.clone())
                .or_else(|| Some(now.to_string())),
            ..base
        },
        Ok(c) if c.verdict == CiVerdict::Green => MainHealth {
            head: Some(head.to_string()),
            ..base
        },
        // Pending, or no check yet: the last known state stands, on the branch just read.
        Ok(_) => match prev {
            Some(p) => MainHealth {
                branch: branch.to_string(),
                pending_head: (p.head.as_deref() != Some(head)).then(|| head.to_string()),
                checked_at: now.to_string(),
                ..p.clone()
            },
            None => MainHealth {
                pending_head: Some(head.to_string()),
                ..base
            },
        },
        // Unreadable: green, as before the tracker.
        Err(_) => MainHealth {
            head: Some(head.to_string()),
            ..base
        },
    }
}

/// THE INHERITED RED TEST: the checks a red pull request fails on, when every one of them is also
/// failing on `main`'s newest concluded head (the same check name) and, for each check whose
/// tests both sides name, the pull request's failing tests are among `main`'s. `None` when any
/// failure is the run's own, when the pull request names no failing check, or `main` is green.
pub fn inherited(pr: &[FailingCheck], main: &MainHealth) -> Option<Vec<String>> {
    if !main.red || pr.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for f in pr {
        let m = main.failing.iter().find(|m| m.name == f.name)?;
        if !f.tests.is_empty()
            && !m.tests.is_empty()
            && !f.tests.iter().all(|t| m.tests.contains(t))
        {
            return None;
        }
        out.push(f.name.clone());
    }
    Some(out)
}

/// The checks a report's [`BLOCKED_PREFIX`] line names, when the report ends with one: its last
/// line that is not blank starts with it, in any case, past any list mark, emphasis or backtick.
/// The names are split on commas, backticks and a closing period trimmed. The phrase earlier in
/// the report (an example, a quote, a line the agent went on past) or inside a sentence, or a
/// quoted line (`>`), does not count.
pub fn blocked_by_main_red(report: &str) -> Option<Vec<String>> {
    let prefix = BLOCKED_PREFIX.to_lowercase();
    let last = report.lines().rev().find(|l| !l.trim().is_empty())?;
    if last.trim_start().starts_with('>') {
        return None;
    }
    std::iter::once(last).find_map(|l| {
        let t = l.trim_start_matches(|c: char| c.is_whitespace() || "-*_`#".contains(c));
        if !t.to_lowercase().starts_with(&prefix) {
            return None;
        }
        let rest = &t[prefix.len()..];
        Some(
            rest.split(',')
                .map(|x| {
                    x.trim()
                        .trim_matches(|c: char| c == '`' || c == '*' || c == '_')
                        .trim_end_matches('.')
                        .trim()
                        .to_string()
                })
                .filter(|x| !x.is_empty())
                .collect(),
        )
    })
}

/// The checks a round's report holds its run on: its [`blocked_by_main_red`] line, only while
/// the hold is on (`[devjob] main_red_hold`). Off, the report is an ordinary report.
pub fn blocked_report(report: Option<&str>, hold_on: bool) -> Option<Vec<String>> {
    report.filter(|_| hold_on).and_then(blocked_by_main_red)
}

/// The checks a run that reported [`BLOCKED_PREFIX`] is held on: those it named that `main` is
/// red on (by check or test name, case ignored), as `main` spells them. A name `main` is not red
/// on holds nothing: the run waits only for failures `main` still has, so one whose named check
/// recovered (even while another turned red) goes at once. A line that names nothing holds on
/// every check `main` is red on. With `main` not known red, what it named (which lets it go).
pub fn hold_checks(named: &[String], main: Option<&MainHealth>) -> Vec<String> {
    let Some(m) = main.filter(|m| m.red) else {
        return named.to_vec();
    };
    if named.is_empty() {
        return m.failing_checks();
    }
    let mut out: Vec<String> = Vec::new();
    for n in named {
        let hit = m.failing.iter().find_map(|f| {
            if f.name.eq_ignore_ascii_case(n) {
                Some(f.name.clone())
            } else {
                f.tests.iter().find(|t| t.eq_ignore_ascii_case(n)).cloned()
            }
        });
        if let Some(h) = hit.filter(|h| !out.contains(h)) {
            out.push(h);
        }
    }
    if out.is_empty() {
        named.to_vec()
    } else {
        out
    }
}

/// Whether a run held on `checks` may go: `main` is no longer red on any of them (or its state is
/// unknown, which counts as green).
pub fn hold_released(checks: &[String], main: Option<&MainHealth>) -> bool {
    !main.is_some_and(|m| m.red_on_any(checks))
}

/// The text of the round queued for a run a red `main` held ([`AUTO_MAIN_GREEN`]).
pub fn main_green_text(base: &str, checks: &[String]) -> String {
    let on = if checks.is_empty() {
        String::new()
    } else {
        format!(" on {}", checks.join(", "))
    };
    format!(
        "{first}\n\n`{base}` is green again{on}: the failures this run stopped on were `{base}`'s, \
         and are fixed there. After that merge, push so CI runs on the new head, then carry on \
         with the run's work and land it as the run's own instructions say.\n",
        first = super::mergebase::merge_base_first(base),
    )
}

/// The one line the push carries when a run is held for a red `main`.
pub fn held_line(run_id: &str, repo: &str, checks: &[String]) -> String {
    format!(
        "{run_id} is waiting: main of {repo} is red on {}; it starts again by itself once main \
         is green.",
        if checks.is_empty() {
            "its CI".to_string()
        } else {
            checks.join(", ")
        }
    )
}

/// Where a queued run goes within its priority while its repository's `main` is red.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// Its text names a failing test and the fix: ahead of the others.
    Fix,
    /// Nothing to do with the failure: where it was.
    Clear,
    /// Its text names a failing test or that test's file: behind the others.
    Avoid,
}

/// Whether `text` names `test`: the whole name, or its last part (after `::`, `.` or `/`) when
/// that is long enough not to match by chance.
pub(super) fn names_test(text: &str, test: &str) -> bool {
    if test.is_empty() {
        return false;
    }
    if text.contains(test) {
        return true;
    }
    let last = test.rsplit([':', '.', '/']).next().unwrap_or(test);
    last.len() >= 8 && last != test && text.contains(last)
}

/// Whether `text` names a fix: the word fix (fixes, fixed, fixing), flake (flaky, flakes,
/// flakiness) or the words root cause, in any case. `prefix` or `fixture` is not a fix.
pub(super) fn names_fix(text: &str) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("root cause") || lower.contains("root-cause") {
        return true;
    }
    lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        matches!(
            w,
            "fix" | "fixes" | "fixed" | "fixing" | "flake" | "flakes" | "flaky" | "flakiness"
        )
    })
}

/// THE QUEUE'S RANK of a run whose draft text (its prompt, and its queued round's text) is
/// `text`, against `main`'s health: [`Rank::Fix`] when it names a failing test and the word fix,
/// flake or root cause; [`Rank::Avoid`] when it names a failing test or its file otherwise;
/// [`Rank::Clear`] else, and always while `main` is green.
pub fn rank(text: &str, main: Option<&MainHealth>) -> Rank {
    let Some(m) = main.filter(|m| m.red) else {
        return Rank::Clear;
    };
    let tests = m.failing_tests();
    let names = tests.iter().any(|t| names_test(text, t));
    if names {
        if names_fix(text) {
            return Rank::Fix;
        }
        return Rank::Avoid;
    }
    if m.failing_files().iter().any(|f| text.contains(f.as_str())) {
        return Rank::Avoid;
    }
    Rank::Clear
}

/// Every repository's health, keyed by its lower case `owner/name`.
pub type HealthMap = BTreeMap<String, MainHealth>;

/// The tracker's state as `main-health.json` holds it; an absent or unreadable file is empty.
pub fn load(path: &std::path::Path) -> HealthMap {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The tracker's half on [`HostRuns`].
impl HostRuns {
    /// `[devjob] main_red_hold` (DJ77). Off, nothing is held for a red `main`: no landing waits
    /// on it, no prompt says it, and a run already held goes at the next pass.
    pub fn set_main_red_hold(&self, on: bool) {
        self.main_red_hold
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// `[devjob] main_red_hold`, as set.
    pub fn main_red_hold_on(&self) -> bool {
        self.main_red_hold
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// What the tracker knows of `repo`'s `main`; `None` when it never read it or the hold is off.
    pub fn main_health_of(&self, repo: &str) -> Option<MainHealth> {
        if !self.main_red_hold_on() {
            return None;
        }
        lock(&self.main_health).get(&repo.to_lowercase()).cloned()
    }

    /// Every repository's health, as `devjob_list` serves it (`main_health`): keyed by
    /// repository, each [`MainHealth::json`].
    pub fn main_health_json(&self) -> Value {
        let map = lock(&self.main_health).clone();
        let mut out = serde_json::Map::new();
        for h in map.values() {
            let mut v = h.json();
            self.known_red_json(h, &mut v);
            out.insert(h.repo.clone(), v);
        }
        Value::Object(out)
    }

    /// Record `h` as its repository's health, on disk too (a failed write is logged; memory
    /// still has it). Answers what it replaced.
    pub fn store_main_health(&self, mut h: MainHealth) -> Option<MainHealth> {
        let mut map = lock(&self.main_health);
        // A pause is changed beside the reads (DJ87): a read never takes one back.
        if let Some(cur) = map.get(&h.repo.to_lowercase()) {
            h.pause = cur.pause.clone();
            h.held = cur.held.clone();
            if h.failure.is_some() && h.failure == cur.paused_failure {
                h.paused_failure = cur.paused_failure.clone();
            }
        }
        let prev = map.insert(h.repo.to_lowercase(), h);
        let path = self.settings.root.join(MAIN_HEALTH_FILE);
        match serde_json::to_vec_pretty(&*map) {
            Ok(b) => {
                if let Err(e) = write_atomic(&path, &b) {
                    eprintln!(
                        "jesse-bridge: hostrun could not write {}: {e}",
                        path.display()
                    );
                }
            }
            Err(e) => eprintln!("jesse-bridge: hostrun could not encode the main health: {e}"),
        }
        prev
    }

    /// The lock one repository's `main` reads take, so two never run at once: a slower answer
    /// for an older head can never overwrite a newer one, and callers that find the state stale
    /// together share one read.
    fn main_read_lock(&self, repo: &str) -> Arc<Mutex<()>> {
        lock(&self.main_reads)
            .entry(repo.to_lowercase())
            .or_default()
            .clone()
    }

    /// Read `repo`'s `branch` now (its head, then that head's check runs) and record what it
    /// comes to ([`next_health`]). Blocking: it asks GitHub, under the repository's read lock.
    pub fn read_main_health(&self, repo: &str, branch: &str, now: u64) -> MainHealth {
        let l = self.main_read_lock(repo);
        let _read = lock(&l);
        self.read_main_health_locked(repo, branch, now).1
    }

    /// Whether a change from `before` to `after` may let a held run or landing go: `main` was red
    /// and is now green, or red on other checks.
    fn may_free(before: Option<&MainHealth>, after: &MainHealth) -> bool {
        before.is_some_and(|b| b.red && (!after.red || b.failing != after.failing))
    }

    /// [`HostRuns::read_main_health`] with the repository's read lock held: what it replaced, and
    /// what it stored.
    fn read_main_health_locked(
        &self,
        repo: &str,
        branch: &str,
        now: u64,
    ) -> (Option<MainHealth>, MainHealth) {
        let prev = lock(&self.main_health).get(&repo.to_lowercase()).cloned();
        let at = rfc(now);
        let h = match self.forge.branch_head(repo, branch) {
            Ok(head) => {
                let mut ci = self.forge.commit_ci(repo, &head);
                let listed = self.known_red_repo(repo);
                let (mut early, mut green) = (false, false);
                if listed {
                    ci = ci.map(|c| {
                        green = c.verdict == CiVerdict::Green;
                        let mut spotted = super::knownred::spot_early(prev.as_ref(), c.clone());
                        early = spotted.verdict != c.verdict;
                        if spotted.verdict == CiVerdict::Red {
                            self.read_main_logs(repo, prev.as_ref(), &mut spotted.failing);
                        }
                        spotted
                    });
                }
                if let Err(e) = &ci {
                    eprintln!(
                        "jesse-bridge: hostrun could not read the checks of {repo} {branch} at {head} (counting it green): {e}"
                    );
                }
                let mut h = next_health(prev.as_ref(), repo, branch, &head, ci, &at);
                if early {
                    h.pending_head = Some(head);
                }
                if listed {
                    h.follow(prev.as_ref(), green, &at);
                    if h.red {
                        self.look_for_fix(&mut h);
                    }
                }
                h
            }
            Err(e) => {
                eprintln!(
                    "jesse-bridge: hostrun could not read {repo}'s {branch} head (counting it green): {e}"
                );
                let mut h = MainHealth {
                    repo: repo.to_string(),
                    branch: branch.to_string(),
                    checked_at: at.clone(),
                    ..MainHealth::default()
                };
                if self.known_red_repo(repo) {
                    h.follow(prev.as_ref(), false, &at);
                }
                h
            }
        };
        let before = self.store_main_health(h.clone());
        let was = before.as_ref().map(|b| b.failing_checks());
        if before.as_ref().map(|b| b.red) != Some(h.red) || was != Some(h.failing_checks()) {
            eprintln!(
                "jesse-bridge: hostrun MAIN {repo} {branch} is {}{}",
                if h.red { "red" } else { "green" },
                if h.red {
                    format!(" on {}", h.failing_checks().join(", "))
                } else {
                    String::new()
                }
            );
        }
        (before, h)
    }

    /// `repo`'s health no older than [`MAIN_CHECK_EVERY_MS`]: what the tracker has, or a fresh
    /// read when it has nothing that recent. `None` while the hold is off. Blocking.
    pub fn main_health_fresh(&self, repo: &str, branch: &str, now: u64) -> Option<MainHealth> {
        if !self.main_red_hold_on() || is_local_repo(repo) {
            return None;
        }
        let fresh = |me: &Self| {
            lock(&me.main_health)
                .get(&repo.to_lowercase())
                .cloned()
                .filter(|h| {
                    ms_of(&h.checked_at)
                        .is_some_and(|t| now.saturating_sub(t) < MAIN_CHECK_EVERY_MS)
                })
        };
        if let Some(h) = fresh(self) {
            return Some(h);
        }
        let l = self.main_read_lock(repo);
        let read = lock(&l);
        // Another caller may have read it while this one waited for the lock.
        if let Some(h) = fresh(self) {
            return Some(h);
        }
        let (before, h) = self.read_main_health_locked(repo, branch, now);
        drop(read);
        self.after_main_read(before.as_ref(), &h);
        Some(h)
    }

    /// What a read of `main` lets go ([`HostRuns::may_free`]), and, once its fix is newly known, a
    /// check now of the landings that wait on it: they may be merged past the failure (DJ87).
    /// Whether anything may go.
    fn after_main_read(&self, before: Option<&MainHealth>, after: &MainHealth) -> bool {
        // Only a change that can let something go is worth a scan of the runs.
        let freed = Self::may_free(before, after) && self.main_turned_green(&after.repo);
        let fix = |h: &MainHealth| h.fix.as_ref().map(|f| f.url.clone());
        let found = after.red
            && after.fix.is_some()
            && before.and_then(fix) != fix(after)
            && self.merges_past_red(&after.repo)
            && self.landings_due(&after.repo, |l| l.main_red.is_some());
        freed || found
    }

    /// `repo`'s `main` read now, however fresh the record is, and what that lets go. Blocking.
    pub(super) fn reread_main(&self, repo: &str, branch: &str, now: u64) -> MainHealth {
        let l = self.main_read_lock(repo);
        let read = lock(&l);
        let (before, h) = self.read_main_health_locked(repo, branch, now);
        drop(read);
        self.after_main_read(before.as_ref(), &h);
        h
    }

    /// The repositories the tracker reads, each with its default branch, keyed by lower case name:
    /// every GitHub repository with a queued, running, reviewing or landing run, and every one
    /// whose record is red or names a pending head, until it is green with nothing pending (DJ85).
    fn tracked_repos(&self) -> BTreeMap<String, (String, String)> {
        let mut out = BTreeMap::new();
        for (_, r) in self.runs() {
            if is_local_repo(&r.repo) {
                continue;
            }
            let moving = matches!(
                r.status,
                RunStatus::Queued | RunStatus::Running | RunStatus::Reviewing
            );
            let landing =
                land::land_status_ok(&r) && r.landing.as_ref().is_some_and(|l| l.ended.is_none());
            if moving || landing {
                let branch = r.default_branch.clone().unwrap_or_else(|| "main".into());
                out.entry(r.repo.to_lowercase())
                    .or_insert((r.repo.clone(), branch));
            }
        }
        for (key, h) in lock(&self.main_health).iter() {
            if (h.red || h.pending_head.is_some()) && !is_local_repo(&h.repo) {
                out.entry(key.clone())
                    .or_insert_with(|| (h.repo.clone(), h.branch.clone()));
            }
        }
        out
    }

    /// THE TRACKER'S STEP of the watcher's pass: every tracked repository whose `main` was last
    /// read [`MAIN_CHECK_EVERY_MS`] ago or more gets a read on its own task. When `main` turns
    /// green on what held a run, the held landings are due at once and the queue is woken.
    pub async fn start_main_checks(self: &Arc<Self>, now: u64) {
        if !self.main_red_hold_on() {
            return;
        }
        let this = self.clone();
        let repos = tokio::task::spawn_blocking(move || this.tracked_repos())
            .await
            .unwrap_or_default();
        let mut inflight = lock(&self.main_checks);
        inflight.retain(|_, h| !h.is_finished());
        for (key, (repo, branch)) in repos {
            if inflight.contains_key(&key) {
                continue;
            }
            let fresh = lock(&self.main_health).get(&key).is_some_and(|h| {
                ms_of(&h.checked_at).is_some_and(|t| now.saturating_sub(t) < MAIN_CHECK_EVERY_MS)
            });
            if fresh {
                continue;
            }
            let this = self.clone();
            inflight.insert(
                key,
                tokio::spawn(async move {
                    let t = this.clone();
                    let freed = tokio::task::spawn_blocking(move || {
                        let l = t.main_read_lock(&repo);
                        let read = lock(&l);
                        let (before, after) = t.read_main_health_locked(&repo, &branch, now);
                        drop(read);
                        t.after_main_read(before.as_ref(), &after)
                    })
                    .await
                    .unwrap_or(false);
                    if freed {
                        this.wake();
                        if let Some(c) = this.cloud_jobs.get() {
                            c.wake();
                        }
                    }
                }),
            );
        }
    }

    /// Wait for every `main` read in flight. For tests.
    #[cfg(test)]
    pub async fn main_checks_settled(&self) {
        loop {
            let handles: Vec<_> = lock(&self.main_checks).drain().map(|(_, h)| h).collect();
            if handles.is_empty() {
                return;
            }
            for h in handles {
                let _ = h.await;
            }
        }
    }

    /// After a read of `repo`'s `main`: every landing of it held on inherited red whose checks
    /// `main` is no longer red on is due a check now, and whether any run (held at its round's
    /// end or at landing) may now go. Takes the gate.
    pub fn main_turned_green(&self, repo: &str) -> bool {
        let main = self.main_health_of(repo);
        let _gate = lock(&self.gate);
        let mut freed = false;
        for (dir, r) in self.runs() {
            if !r.repo.eq_ignore_ascii_case(repo) {
                continue;
            }
            if let Some(h) = &r.main_red {
                if r.status == RunStatus::Queued && hold_released(&h.checks, main.as_ref()) {
                    freed = true;
                }
            }
            let held = r
                .landing
                .as_ref()
                .filter(|l| l.ended.is_none() && !l.due)
                .and_then(|l| l.main_red.clone());
            if let Some(checks) = held {
                if hold_released(&checks, main.as_ref()) {
                    let _ = update_run(&dir, |x| {
                        if let Some(l) = x.landing.as_mut() {
                            l.due = true;
                        }
                    });
                    freed = true;
                }
            }
        }
        freed
    }

    /// What a round of `repo` starting at `now` is told of its red `main`
    /// ([`MainHealth::sentence`]); nothing on an old record ([`MainHealth::red_now`]).
    pub fn main_red_note(&self, repo: &str, now: u64) -> Option<String> {
        let h = self.main_health_of(repo).filter(|h| h.red_now(now))?;
        let mut s = h.sentence()?;
        if let Some(f) = h.fix.as_ref().filter(|_| self.known_red_repo(repo)) {
            s.push_str(&super::knownred::fix_sentence(
                &f.url,
                self.merges_past_red(repo),
                self.pauses_ci(repo),
            ));
        }
        Some(s)
    }

    /// Let go every queued run a red `main` held whose checks it is no longer red on (or every
    /// one, with the hold off): its hold and its wait are cleared, so the queue takes it at its
    /// own priority. The caller holds the gate and passes the runs it read under it. Answers the
    /// runs let go; with none, nothing was written and the caller's snapshot still stands.
    pub(crate) fn release_main_red_locked(&self, runs: &[(PathBuf, RunRecord)]) -> Vec<String> {
        let on = self.main_red_hold_on();
        let mut out = Vec::new();
        for (dir, r) in runs {
            let Some(h) = &r.main_red else {
                continue;
            };
            let go = r.status != RunStatus::Queued
                || !on
                || hold_released(&h.checks, self.main_health_of(&r.repo).as_ref());
            if !go {
                continue;
            }
            let wait = waiting_main_red(&r.repo);
            let _ = update_run(dir, |x| {
                x.main_red = None;
                if x.waiting_for.as_deref() == Some(wait.as_str()) {
                    x.waiting_for = x.on_cloud().then(|| WAITING_CLOUD.to_string());
                }
            });
            if r.status == RunStatus::Queued {
                eprintln!(
                    "jesse-bridge: hostrun {} main of {} is green on {}; its round goes to the queue",
                    r.run_id,
                    r.repo,
                    h.checks.join(", ")
                );
                out.push(r.run_id.clone());
            }
        }
        out
    }

    /// A queued run a red `main` holds: its `waiting_for` says so. Whether it is held.
    pub(crate) fn mark_main_red_wait(dir: &Path, r: &RunRecord) -> bool {
        if r.main_red.is_none() {
            return false;
        }
        let w = waiting_main_red(&r.repo);
        if r.waiting_for.as_deref() != Some(w.as_str()) {
            let _ = update_run(dir, |x| {
                if x.status == RunStatus::Queued && x.main_red.is_some() {
                    if x.waiting_for.as_deref() == Some(WAITING_PACING) {
                        x.resume_at = None;
                    }
                    x.waiting_for = Some(w.clone());
                }
            });
        }
        true
    }

    /// Each queued run's [`Rank`] among `runs`, for the ones whose repository's `main` is red at
    /// `now` ([`MainHealth::red_now`]): read from its draft (`section.md`) and its queued round's
    /// text. Empty while no `main` is.
    pub fn queue_ranks<'a>(
        &self,
        runs: impl IntoIterator<Item = &'a RunRecord>,
        now: u64,
    ) -> HashMap<String, Rank> {
        let mut out = HashMap::new();
        if !self.main_red_hold_on() {
            return out;
        }
        let map = lock(&self.main_health).clone();
        if !map.values().any(|h| h.red_now(now)) {
            return out;
        }
        for r in runs {
            if r.status != RunStatus::Queued {
                continue;
            }
            let Some(h) = map.get(&r.repo.to_lowercase()).filter(|h| h.red_now(now)) else {
                continue;
            };
            let mut text =
                std::fs::read_to_string(self.settings.run_dir(&r.run_id).join(SECTION_MD))
                    .unwrap_or_default();
            if let Some(t) = r.round().and_then(|x| x.text.as_deref()) {
                text.push('\n');
                text.push_str(t);
            }
            let k = rank(&text, Some(h));
            if k != Rank::Clear {
                out.insert(r.run_id.clone(), k);
            }
        }
        out
    }

    /// A round of `rec` ended [`BLOCKED_PREFIX`] on `named`: its next round ([`AUTO_MAIN_GREEN`])
    /// is queued now and held (`waiting_for` `main red <repo>`) until `main` is green on the
    /// checks it waits on ([`hold_checks`]). A record too old to go by is read afresh first (DJ85); any
    /// other is taken as it is, so the watcher seldom waits for GitHub here. Not Needs me, no
    /// alert. Blocking. The caller does not hold
    /// the gate: what the round needs from origin is read off it, as a hand off does. Answers
    /// the record as it then stands; one whose round could not be queued stays as it ended.
    pub(crate) fn hold_for_main_red(&self, rec: RunRecord, named: &[String]) -> RunRecord {
        let base = rec.default_branch.clone().unwrap_or_else(|| "main".into());
        let now = now_ms();
        let main = self
            .main_health_of(&rec.repo)
            .filter(|h| h.read_lately(now))
            .or_else(|| self.main_health_fresh(&rec.repo, &base, now));
        let checks = hold_checks(named, main.as_ref());
        let text = main_green_text(&base, &checks);
        let prepared = self.prepare_round(&rec);
        let _gate = lock(&self.gate);
        let dir = self.settings.run_dir(&rec.run_id);
        let Ok(cur) = read_run(&dir) else {
            return rec;
        };
        if cur.rounds.len() != rec.rounds.len() || cur.status != rec.status {
            return cur;
        }
        let since = rfc(now_ms());
        let wait = waiting_main_red(&cur.repo);
        let queued = prepared.and_then(|note| {
            self.queue_round_prepared(&cur, &text, Some(AUTO_MAIN_GREEN), note, |r, _| {
                r.main_red = Some(MainRedHold {
                    checks: checks.clone(),
                    since: since.clone(),
                });
                r.waiting_for = Some(wait.clone());
            })
        });
        match queued {
            Ok(r) => {
                eprintln!(
                    "jesse-bridge: hostrun {} WAITING for main of {} to be green on {}",
                    r.run_id,
                    r.repo,
                    checks.join(", ")
                );
                r
            }
            Err(e) => {
                eprintln!(
                    "jesse-bridge: hostrun {}: blocked by main red, but its next round could not be queued (left as it ended): {}",
                    rec.run_id,
                    e.message()
                );
                cur
            }
        }
    }

    /// The one push for a run a red `main` just held: sent when `rec` is queued, held, and its
    /// held round has not started.
    pub async fn push_main_red(&self, rec: &RunRecord) {
        let Some(h) = rec.main_red.as_ref().filter(|_| {
            rec.status == RunStatus::Queued
                && rec.round().is_some_and(|x| {
                    x.auto.as_deref() == Some(AUTO_MAIN_GREEN) && x.started_at.is_none()
                })
        }) else {
            return;
        };
        self.send_effects(vec![Effect::Push {
            title: format!("Run {} waiting for main", rec.run_id),
            body: held_line(&rec.run_id, &rec.repo, &h.checks),
            run_id: rec.run_id.clone(),
        }])
        .await;
    }
}
