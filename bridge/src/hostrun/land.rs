//! The land sweep (DJ64): a run that merges its own pull request never ends with that pull
//! request open and unmerged while nobody acts.
//!
//! A cloud Job gets three CI waits after its agent exits, and a Studio agent may stop with CI
//! still red. Either way the round reports a pull request, the run settles `reported`, and before
//! this sweep nothing ever rounded it again: about 25 trovato pull requests sat idle for up to five
//! days in December 2026. Now a round that ends `reported` on a run that merges
//! ([`HostRuns::lands`]) and names its pull request marks the run due ([`Landing::due`]), and the
//! watcher's land step ([`HostRuns::start_land_checks`], after the merge watch) reads that pull
//! request on its own task, as the merge watch does, and decides in this order:
//!
//! 1. merged or closed: the landing ends; nothing more.
//! 2. CI pending: wait, and ask again in [`LAND_CHECK_EVERY_MS`] (pending on one head for over
//!    [`LAND_RED_WAIT_MS`] counts as red).
//! 3. conflicting: a land round to merge `origin/main` and resolve.
//! 4. green and mergeable: a land round to merge.
//! 5. red only on checks `main` is red on too (DJ77, [`super::mainhealth`]): wait, `main red:
//!    <checks>`, outside the cap; once `main` is green on them, a land round at once.
//!    On a listed repository (DJ87, [`super::knownred`]) the bridge first tries to merge it past
//!    that failure, while the fix of `main` is open.
//! 6. red or no CI: a land round to fix and re-trigger; but when the last land round started
//!    from the same `main` and still ended red, only after [`LAND_RED_WAIT_MS`].
//! 7. [`LAND_ROUND_CAP`] land rounds in a row already: the run goes `needs_you`, with hourly reminders.
//!
//! A land round is queued as a reply is ([`HostRuns::queue_round_prepared`]) with `auto` set to
//! [`AUTO_LAND`], at the run's own priority, author rules and review mode (a cloud land round runs
//! as `ReviewMode::Answer`, so its Job merges at green). At most [`LAND_PER_REPO`] land rounds of
//! one repository are queued or running at once, oldest pull request first.
//!
//! CURRENT AND FUTURE RUNS. (a) Every land round starts by merging the newest `origin/main`
//! ([`land_text`]), so a fix merged to `main` reaches the pull request on its next round. (b) A
//! base head newer than the one the last land round started from is a reason to round a red pull
//! request at once ([`land_step`]): when a CI fix merges, every red pull request of a merging run
//! is rounded on its next check. (c) A run still queued or running is cut from, or rebased onto,
//! `main` already, and is swept when it ends. (d) On the first pass after the bridge starts, every
//! eligible record already on disk, however old (an automatic archive for age buries nothing), is read
//! for its pull request ([`HostRuns::backfill_landings`]) and swept, so pull requests left idle by an
//! older bridge are picked up with no hand reply, [`LAND_PER_REPO`] at a time, oldest first.

use serde::{Deserialize, Serialize};

use super::sys::{CiVerdict, Mergeable, PullLanding};
use super::*;

/// The automatic round the land sweep queues ([`Round::auto`]).
pub const AUTO_LAND: &str = "land";
/// The normal round that follows a land round too big for one (DJ76): it ran out of its agent
/// budget ([`DEFAULT_LAND_ROUND_AGENT_MINUTES`]), or its agent said [`NEEDS_NORMAL_ROUND`]. Not a
/// land round: a `land_rounds_only` pool never takes it ([`RunRecord::is_pull_round`]), and the
/// cap passes over it ([`land_rounds_used`]).
pub const AUTO_HANDOFF: &str = "handoff";
/// The default `[devjob] land_round_agent_minutes`: a land round's agent time limit, on the
/// cloud (the Job's CI waits and merge come after it, outside it) and on the Studio.
pub const DEFAULT_LAND_ROUND_AGENT_MINUTES: u64 = 60;
/// What a land round's agent says in its report when the work needs more than a land round.
pub const NEEDS_NORMAL_ROUND: &str = "needs a normal round";
/// How often the sweep reads an open pull request of a run it watches.
pub const LAND_CHECK_EVERY_MS: u64 = 10 * 60 * 1000;
/// Land rounds in a row before the run needs Jeremy: no round of any other kind between them
/// but the ones [`land_rounds_used`] passes over (a carry, or the normal round a land round
/// handed off to).
pub const LAND_ROUND_CAP: u32 = 4;
/// Land rounds of one repository queued or running at once.
pub const LAND_PER_REPO: usize = 3;
/// How long a pull request still red after a land round from the same `main` waits before the
/// next one; and how long CI may stay pending on one head before it counts as red.
pub const LAND_RED_WAIT_MS: u64 = 6 * 60 * 60 * 1000;
/// Land checks in flight at once, over every repository: a restart with many records on disk
/// reads them a few at a time.
pub const LAND_CHECKS_AT_ONCE: usize = 8;

/// The land sweep's state for one run ([`RunRecord::landing`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landing {
    /// The run's pull request: `https://github.com/<owner>/<repo>/pull/<number>`.
    pub url: String,
    /// A round just ended with it named: check it at the next pass.
    #[serde(default)]
    pub due: bool,
    /// Checks in a row whose land round could not be prepared (the run's branch gone from
    /// origin, its worktree beyond restoring): at [`LAND_ROUND_CAP`] the run needs Jeremy.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub prepare_failures: u32,
    /// The base branch's head when the last land round was queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    /// The last check's verdict: `green`, `red`, `pending`, `none`, `conflicting`, `merged`,
    /// `closed`, or `unread` when GitHub did not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    /// When the sweep last read the pull request (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    /// The pull request's head commit at the last check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// Since when CI has been pending on `head_sha`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_since: Option<String>,
    /// The run's round count when the cap sent it to Jeremy: until a round of another kind
    /// follows, the sweep leaves it alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capped_at_round: Option<u32>,
    /// The cap's line: `NEEDS YOU: <url> is still open (<verdict>) after 4 automatic land rounds.`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    /// How the landing ended: `merged at <time> as <sha>` or `closed without merging`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// The checks the last check found red on the pull request and on `main` alike (DJ77,
    /// [`super::mainhealth::inherited`]): it waits for `main` rather than taking a land round.
    /// Once `main` is green on them, the next check rounds it at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_red: Option<Vec<String>>,
    /// The bridge merged it past `main`'s known failure (DJ87, [`super::knownred`]): the checks and
    /// tests that were red, and the fix that was open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub past_main_red: Option<super::knownred::PastMainRed>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Whether the run stands where the sweep may check it: `reported`, or closed only because its
/// report was archived, and not archived by Jeremy or with its item ticked.
pub fn land_status_ok(r: &RunRecord) -> bool {
    let status = match r.status {
        RunStatus::Reported => true,
        RunStatus::Closed => r.closed_reason.as_deref() == Some(CLOSED_REPORT_ARCHIVED),
        _ => false,
    };
    status
        && matches!(
            r.archived_reason.as_deref(),
            None | Some(ARCHIVED_REPORT_ARCHIVED) | Some(ARCHIVED_AGED)
        )
}

impl Landing {
    /// The landing after a round that ended naming `url`: due a check, any earlier end or cap
    /// cleared, the base of the last land round kept (the red wait reads it).
    pub fn after_round(prev: Option<Landing>, url: String) -> Landing {
        match prev {
            Some(p) if p.url == url => Landing {
                due: true,
                ended: None,
                stopped: None,
                capped_at_round: None,
                prepare_failures: 0,
                ..p
            },
            _ => Landing {
                url,
                due: true,
                ..Landing::default()
            },
        }
    }

    /// Whether the sweep asks GitHub about it at `now`.
    pub fn check_due(&self, now: u64) -> bool {
        self.ended.is_none()
            && (self.due
                || ms_opt(&self.checked_at)
                    .is_none_or(|t| now.saturating_sub(t) >= LAND_CHECK_EVERY_MS))
    }
}

/// What a land round is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandNeed {
    /// The pull request conflicts with its base: merge it in and resolve.
    Resolve,
    /// Green and mergeable: merge it.
    Merge,
    /// Red, no CI, or pending for too long on one head: fix and re-trigger.
    Fix(CiVerdict),
}

/// What one check of a pull request comes to ([`land_step`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandStep {
    /// Merged or closed: how, for [`Landing::ended`].
    Ended(String),
    /// Nothing to do yet: the verdict, for [`Landing::verdict`].
    Wait(String),
    /// A land round is needed (or, at the cap, Jeremy).
    Land(LandNeed),
}

/// How many land rounds in a row the run has had: its rounds from the newest back, counting
/// [`AUTO_LAND`] ones and passing over the ones that only carry a round on (a capped cloud Job's
/// continuation, the usage limit's resume, an interruption's restart), up to the first round of
/// any other kind (Jeremy's reply, a review's hand off, a merge resume). The normal round a land
/// round handed its work to ([`AUTO_HANDOFF`]) is passed over too: it neither counts nor ends
/// the count.
pub fn land_rounds_used(r: &RunRecord) -> u32 {
    let mut n = 0;
    for x in r.rounds.iter().rev() {
        match x.auto.as_deref() {
            Some(AUTO_LAND) => n += 1,
            // A normal round a land round handed its work to (DJ76) neither counts nor ends the
            // count: land rounds that keep handing off still reach the cap.
            Some(AUTO_CONTINUATION)
            | Some(AUTO_LIMIT)
            | Some(AUTO_RESTART)
            | Some(AUTO_HANDOFF) => {}
            _ => break,
        }
    }
    n
}

/// The round the run's current round belongs to: the newest round that only carries none on
/// (a capped cloud Job's continuation, the usage limit's resume, an interruption's restart).
fn live_round(r: &RunRecord) -> Option<&Round> {
    r.rounds.iter().rev().find(|x| {
        !matches!(
            x.auto.as_deref(),
            Some(AUTO_CONTINUATION) | Some(AUTO_LIMIT) | Some(AUTO_RESTART)
        )
    })
}

/// Whether the run's current round is a land round, or carries one on: its [`live_round`] is
/// [`AUTO_LAND`]. What [`LAND_PER_REPO`] counts, while the run moves.
pub fn land_round_live_kind(r: &RunRecord) -> bool {
    live_round(r).is_some_and(|x| x.auto.as_deref() == Some(AUTO_LAND))
}

/// Whether the run's current round is the normal round a land round handed off to
/// ([`AUTO_HANDOFF`]), or carries one on.
pub fn handoff_round_live(r: &RunRecord) -> bool {
    live_round(r).is_some_and(|x| x.auto.as_deref() == Some(AUTO_HANDOFF))
}

/// The agent budget of the run's current land round, in minutes (DJ76): the one stamped on it
/// when the land sweep queued it ([`Round::agent_budget_minutes`]), carried on by its
/// continuation, limit resume or restart. `None` for any other round, and for a land round
/// queued before land rounds had a budget, which keeps the run's own limit and is never stopped
/// or handed off for it.
pub fn land_budget(r: &RunRecord) -> Option<u64> {
    live_round(r)
        .filter(|x| x.auto.as_deref() == Some(AUTO_LAND))
        .and_then(|x| x.agent_budget_minutes)
}

/// Whether an agent's report says its work [`NEEDS_NORMAL_ROUND`]: a line that starts with it,
/// in any case, past any list mark, quote mark, emphasis or backtick. The phrase inside a
/// sentence (quoted, or denied) does not count.
pub fn asks_normal_round(report: &str) -> bool {
    report.lines().any(|l| {
        l.trim_start_matches(|c: char| c.is_whitespace() || "-*>_`#".contains(c))
            .to_lowercase()
            .starts_with(NEEDS_NORMAL_ROUND)
    })
}

/// Why a land round's work goes to a normal round when its agent ran out of its budget.
pub fn over_budget_reason(minutes: u64) -> String {
    format!("the land round ran out of its {minutes} minute agent budget")
}

/// Why it goes there when its agent said so.
pub const ASKED_REASON: &str = "the land round's agent said it needs a normal round";

/// The one line the report and the push carry when a land round hands off (DJ76).
pub fn handoff_line(reason: &str) -> String {
    format!("{HANDED_OFF_PREFIX}{reason}{HANDED_OFF_TAIL}")
}

/// The prefix of [`handoff_line`].
pub const HANDED_OFF_PREFIX: &str = "HANDED OFF: ";
const HANDED_OFF_TAIL: &str = "; its next round is a normal round, not a land round.";

/// A cloud land round's report already written with its [`handoff_line`] (a retried pass): the
/// reason, and the checkpoint commit the line names after it, when it names one
/// (`Its work is saved on jesse/<slug>-wip at <sha>.`).
pub fn reported_handoff(report: &str) -> Option<(String, Option<String>)> {
    let line = report
        .lines()
        .find_map(|l| l.strip_prefix(HANDED_OFF_PREFIX))?;
    let (why, rest) = line.split_once(HANDED_OFF_TAIL)?;
    let sha = rest
        .trim()
        .strip_prefix("Its work is saved on ")
        .and_then(|r| r.split_once(" at "))
        .map(|(_, sha)| sha.trim_end_matches('.').to_string())
        .filter(|sha| !sha.is_empty() && sha.chars().all(|c| c.is_ascii_hexdigit()));
    Some((why.to_string(), sha))
}

/// The line a land round that handed off goes to Jeremy with when its normal round could not
/// be queued (its branch gone from origin, say).
pub fn handoff_failed_line(reason: &str, error: &str) -> String {
    format!(
        "{NEEDS_YOU_PREFIX} {reason}, and its normal round could not be queued: {error}. Reply to \
         give it one."
    )
}

/// The push line of a land round that just handed off: the record's current round is the
/// queued [`AUTO_HANDOFF`] round, not started, and the round before it says why.
pub fn fresh_handoff(r: &RunRecord) -> Option<String> {
    let (cur, prev) = match r.rounds.as_slice() {
        [.., p, c] => (c, p),
        _ => return None,
    };
    if r.status != RunStatus::Queued
        || cur.auto.as_deref() != Some(AUTO_HANDOFF)
        || cur.started_at.is_some()
    {
        return None;
    }
    prev.handed_off.as_deref().map(handoff_line)
}

/// The normal round's text: what happened, and to finish the work and land it. `checkpoint` is
/// the branch and commit a cloud Job's agent stopped at its budget saved its unfinished work at,
/// as the bridge checked it when the Job ended; none otherwise, and then none is named.
pub fn handoff_text(reason: &str, base: &str, checkpoint: Option<(&str, &str)>) -> String {
    let saved = match checkpoint {
        Some((branch, sha)) => format!(
            " The land round's unfinished work is saved on `{branch}` at commit {sha}: start \
             from that commit, and from no other on that branch."
        ),
        None => String::new(),
    };
    format!(
        "{first}\n\nThe last automatic land round stopped unmerged: {reason}. This is a normal \
         round, with the run's full time: after that merge, finish resolving the conflicts and \
         fixing what the merge broke, build and run the tests, and land the pull request as the \
         run's own instructions say.{saved}\n",
        first = super::mergebase::merge_base_first(base),
    )
}

/// When the newest land round finished, in ms.
fn last_land_finished_ms(r: &RunRecord) -> Option<u64> {
    let i = r
        .rounds
        .iter()
        .rposition(|x| x.auto.as_deref() == Some(AUTO_LAND))?;
    // A continuation of it is the same round going on: the last of them finished it.
    r.rounds[i..]
        .iter()
        .take_while(|x| {
            matches!(
                x.auto.as_deref(),
                Some(AUTO_LAND) | Some(AUTO_CONTINUATION) | Some(AUTO_LIMIT) | Some(AUTO_RESTART)
            )
        })
        .filter_map(|x| ms_opt(&x.finished_at))
        .max()
}

/// `owner/name` of a pull request URL, lower case.
fn repo_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}").to_lowercase())
}

/// Whether `url` is a pull request of `repo`.
pub fn pull_of_repo(url: &str, repo: &str) -> bool {
    repo_of(url).is_some_and(|r| r == repo.to_lowercase())
}

/// The last pull request of `repo` that `report` names ([`pull_request_url`]). Another
/// repository's pull request is never the run's; of its own repository's the last is taken: a
/// cloud report lists the parts it shipped first and its own last, and undelivered messages go
/// ahead of a report's text. One that is still not the run's own is caught by its head branch
/// when it is read ([`HostRuns::check_land`]).
pub fn run_pull_url(report: &str, repo: &str) -> Option<String> {
    let mut rest = report;
    let mut found = None;
    while let Some(url) = pull_request_url(rest) {
        if pull_of_repo(&url, repo) {
            found = Some(url);
        }
        let Some(at) = rest.find("https://github.com/") else {
            break;
        };
        rest = &rest[at + "https://github.com/".len()..];
    }
    found
}

/// The verdict a check records: `merged`, `closed`, `conflicting`, or the CI verdict.
fn verdict_of(p: &PullLanding) -> String {
    match p.state {
        PrState::Merged => "merged".into(),
        PrState::Closed => "closed".into(),
        PrState::Open if p.mergeable == Mergeable::Conflicting => "conflicting".into(),
        PrState::Open => p.ci.label().into(),
    }
}

/// THE DECISION for one read of an open (or just ended) pull request, in the module's order. `l`
/// is the landing as it stood before this check, `used` the land rounds in a row
/// ([`land_rounds_used`]), `last_land_ms` when the newest of them finished, `base_now` the base
/// branch's head as just read (`None` when it could not be read), `inherited` the failing checks
/// the pull request shares with a red `main` when every one of its failures is `main`'s
/// ([`super::mainhealth::inherited`]). The cap is the caller's.
pub fn land_step(
    p: &PullLanding,
    l: &Landing,
    used: u32,
    last_land_ms: Option<u64>,
    base_now: Option<&str>,
    inherited: Option<&[String]>,
    now: u64,
) -> LandStep {
    match p.state {
        PrState::Merged => {
            return LandStep::Ended(match (&p.merged_at, &p.merge_commit) {
                (Some(at), Some(sha)) => format!("merged {}", merged_facts(at, sha)),
                _ => "merged".into(),
            })
        }
        PrState::Closed => return LandStep::Ended("closed without merging".into()),
        PrState::Open => {}
    }
    let ci = p.ci;
    if ci == CiVerdict::Pending {
        // Pending on the same head for longer than the red wait: a check that never reports.
        let stuck = p.head_sha.is_some()
            && l.head_sha == p.head_sha
            && ms_opt(&l.pending_since).is_some_and(|t| now.saturating_sub(t) >= LAND_RED_WAIT_MS);
        if !stuck {
            return LandStep::Wait("pending".into());
        }
    }
    if p.mergeable == Mergeable::Conflicting {
        return LandStep::Land(LandNeed::Resolve);
    }
    if ci == CiVerdict::Green {
        if p.mergeable == Mergeable::Mergeable {
            return LandStep::Land(LandNeed::Merge);
        }
        // GitHub computes mergeability lazily: ask again, once. Green and still unknown on the
        // same head at the next check is rounded to merge, so an answer that never settles
        // cannot keep the run waiting (and the cap from firing) for ever.
        if l.verdict.as_deref() == Some("green") && l.head_sha.is_some() && l.head_sha == p.head_sha
        {
            return LandStep::Land(LandNeed::Merge);
        }
        return LandStep::Wait("green".into());
    }
    // Red only where `main` is red too (DJ77): not the run's to fix. It waits for `main`, and the
    // wait is no land round, so it never counts toward the cap.
    if ci == CiVerdict::Red {
        if let Some(checks) = inherited.filter(|c| !c.is_empty()) {
            return LandStep::Wait(main_red_verdict(checks));
        }
    }
    // Red (or none, or stuck): a land round, unless the last one started from this very `main`
    // and still ended red, and the wait since has not passed. A `main` that moved since (a CI fix
    // merged, say) rounds it at once. A base that could not be read counts as unmoved. A pull
    // request the last check held on `main`'s red, which `main` no longer shares, counts as
    // moved: `main` was fixed (perhaps by a re-run on the same head).
    let same_base = l.main_red.is_none()
        && match base_now {
            Some(b) => l.base_sha.as_deref() == Some(b),
            None => true,
        };
    // At the cap nothing more is automatic: Jeremy hears at once rather than after the wait.
    if used > 0
        && used < LAND_ROUND_CAP
        && same_base
        && last_land_ms.is_some_and(|f| now.saturating_sub(f) < LAND_RED_WAIT_MS)
    {
        return LandStep::Wait(ci.label().into());
    }
    LandStep::Land(LandNeed::Fix(ci))
}

/// The verdict a pull request held on `main`'s red records ([`LandStep::Wait`]).
pub fn main_red_verdict(checks: &[String]) -> String {
    format!("main red: {}", checks.join(", "))
}

/// THE LAND ROUND'S TEXT, what the agent is told: merge the newest base first (never rebase,
/// never force push), then the verdict's task, the rule for a failure this change did not cause,
/// and the run's own way to merge: a Studio run merges itself once CI is green on the head
/// commit; a cloud run commits only and its Job merges at green (the Job already rebases onto a
/// fresh `origin/main` before it pushes, which the agent keeps).
pub fn land_text(need: LandNeed, url: &str, base: &str, cloud: bool) -> String {
    land_text_within(need, url, base, cloud, DEFAULT_LAND_ROUND_AGENT_MINUTES)
}

/// [`land_text`] for a land round whose agent budget is `minutes` ([`land_scope`]).
pub fn land_text_within(
    need: LandNeed,
    url: &str,
    base: &str,
    cloud: bool,
    minutes: u64,
) -> String {
    let number = pull_number(url)
        .map(|n| n.to_string())
        .unwrap_or_else(|| url.to_string());
    let task = match need {
        LandNeed::Resolve => format!(
            "The pull request conflicts with `origin/{base}`: resolve every conflict in that \
             merge, keeping both this change's intent and what landed on `{base}`, then build and \
             run the tests."
        ),
        LandNeed::Merge => format!(
            "CI is green on the pull request's head. If the merge of \
             `origin/{base}` brought anything new, build and run the tests on it before you go \
             on."
        ),
        LandNeed::Fix(CiVerdict::None) => {
            "No CI ran on the pull request's head: push so that CI runs on it (an empty commit \
             will do), then read what it finds."
                .to_string()
        }
        LandNeed::Fix(CiVerdict::Pending) => {
            "CI has been pending on the pull request's head for hours without an answer: \
             re-trigger it with an empty commit, then read what it finds."
                .to_string()
        }
        LandNeed::Fix(_) => {
            "CI is red on the pull request's head: read the failing checks' logs and fix what \
             they report."
                .to_string()
        }
    };
    let rule = format!(
        "Fix any failure this change caused. A failing check in code this change did not touch \
         that passes on `{base}` is not yours to fix: name it in your report and re-trigger CI \
         with an empty commit (`git commit --allow-empty -m \"Re-trigger CI\"`). Never edit that \
         test, its weight or any time budget."
    );
    let merge = if cloud {
        format!(
            "Commit only. This Job pushes, waits for CI on the head commit and merges at green \
             by itself. It already rebases the branch onto a freshly fetched `origin/{base}` \
             before it pushes: keep that, and do not fight it."
        )
    } else {
        format!(
            "Push, and once every check is green on the head commit merge it yourself: \
             `gh pr merge {number} --squash --delete-branch --admin --subject \"$title \
             (#{number})\" --body \"$body\"` (mark it ready first with `gh pr ready {number}` \
             if it is a draft). {rule} Then confirm `{base}` CI started on the merge commit, \
             and start any workflow that runs on a push to `{base}` and did not with `gh \
             workflow run <workflow> --ref {base}`. If CI is still red when you stop, say so in \
             your report.",
            rule = super::review::SQUASH_MESSAGE_RULE.replace("<n>", &number),
        )
    };
    format!(
        "{first}\n\n{task}\n\n{rule}\n\n{merge}\n\n{scope}\n\nThis is an automatic \
         land round: the run merges its own pull request, {url}, and it is still open. The \
         bridge rounds it again while it stays open, at most {LAND_ROUND_CAP} times in a row \
         before it asks Jeremy.\n",
        first = super::mergebase::merge_base_first(base),
        scope = land_scope(base, minutes),
    )
}

/// What a land round is for and how long it has (DJ76): only the conflicts with the base and
/// the failures the merge caused, within its agent budget; work that needs more goes to a normal
/// round, which the agent asks for by saying [`NEEDS_NORMAL_ROUND`].
pub fn land_scope(base: &str, minutes: u64) -> String {
    let time = if minutes.is_multiple_of(60) && minutes >= 60 {
        match minutes / 60 {
            1 => "about an hour".to_string(),
            h => format!("about {h} hours"),
        }
    } else {
        format!("about {minutes} minutes")
    };
    format!(
        "This round only resolves conflicts with `{base}` and fixes failures the merge caused, \
         within {time}. If it needs more, commit what is done, start a line of your report with \
         `{NEEDS_NORMAL_ROUND}` and say why, and stop: the bridge then gives the work a normal \
         round."
    )
}

/// The line when a land round could not be prepared [`LAND_ROUND_CAP`] checks in a row.
pub fn land_unprepared_line(url: &str, why: &str) -> String {
    format!(
        "{NEEDS_YOU_PREFIX} {url} is still open and its land round could not be prepared \
         {LAND_ROUND_CAP} checks in a row: {why}"
    )
}

/// The cap's line ([`Landing::stopped`]), the first line of its push.
pub fn land_cap_line(url: &str, verdict: &str) -> String {
    format!(
        "{NEEDS_YOU_PREFIX} {url} is still open ({verdict}) after {LAND_ROUND_CAP} automatic \
         land rounds."
    )
}

/// The landing as the routes and the tools serve it: the pull request, land rounds used of the
/// cap, the last verdict and check, and when the next check is due. `None` for a run the sweep
/// never looked at.
pub fn landing_json(r: &RunRecord) -> Option<Value> {
    let l = r.landing.as_ref()?;
    // A queued or running round, a close by Jeremy, an end or the cap: no check is coming.
    let watching =
        l.ended.is_none() && l.capped_at_round != Some(r.rounds.len() as u32) && land_status_ok(r);
    let next = if !watching {
        None
    } else if l.due || l.checked_at.is_none() {
        r.finished_at.clone().or_else(|| l.checked_at.clone())
    } else {
        ms_opt(&l.checked_at).map(|t| rfc(t + LAND_CHECK_EVERY_MS))
    };
    let mut v = json!({
        "url": l.url,
        "rounds_used": land_rounds_used(r),
        "round_cap": LAND_ROUND_CAP,
        "verdict": l.verdict,
        "checked_at": l.checked_at,
        "next_check_at": next,
        "due": l.due,
        "ended": l.ended,
        "stopped": l.stopped,
        "main_red": l.main_red,
    });
    if let Some(p) = &l.past_main_red {
        v["past_main_red"] = json!(p);
    }
    Some(v)
}

/// How one land check came out, under the gate ([`HostRuns::check_land`]).
enum LandOutcome {
    /// Nothing to send.
    Done,
    /// A land round was queued: pump the queue.
    Queued,
    /// The cap sent the run to Jeremy; its alert goes out through the attention reconcile.
    Capped,
}

impl HostRuns {
    /// The checks a red pull request `p` of `repo` fails on, when every one of them is failing
    /// on `repo`'s red `main` too ([`super::mainhealth::inherited`]); `None` otherwise, or while
    /// `main` is green or unknown. The pull request's failing tests are read only when `main`
    /// names tests for one of its checks. Blocking: it may ask GitHub.
    pub(crate) fn inherited_red(
        &self,
        repo: &str,
        p: &PullLanding,
        now: u64,
    ) -> Option<Vec<String>> {
        if p.failing_checks.is_empty() {
            return None;
        }
        let main = self.main_health_fresh(repo, &p.base, now)?;
        if !main.red {
            return None;
        }
        let mut pr: Vec<super::sys::FailingCheck> = p
            .failing_checks
            .iter()
            .map(|n| super::sys::FailingCheck {
                name: n.clone(),
                ..Default::default()
            })
            .collect();
        // Names first: a failure `main` does not have is the run's own, with no more reads.
        super::mainhealth::inherited(&pr, &main)?;
        let tests_named = main
            .failing
            .iter()
            .any(|m| !m.tests.is_empty() && p.failing_checks.contains(&m.name));
        if let (true, Some(head)) = (tests_named, p.head_sha.as_deref()) {
            match self.forge.commit_ci(repo, head) {
                Ok(ci) => {
                    for f in pr.iter_mut() {
                        if let Some(c) = ci.failing.iter().find(|c| c.name == f.name) {
                            f.tests = c.tests.clone();
                        }
                    }
                }
                Err(e) => eprintln!(
                    "jesse-bridge: hostrun could not read the failing tests of {repo} {head} \
                     (comparing check names only): {e}"
                ),
            }
        }
        super::mainhealth::inherited(&pr, &main)
    }

    /// Whether the run merges its own pull request: a cloud run whose merge decision is at green
    /// ([`crate::devjob::cloud::merge_decision`], what its Job is made with), a Studio run whose
    /// recorded `merges` says so. Never a `local/` repository nor one on the merge deny list.
    pub fn lands(&self, r: &RunRecord) -> bool {
        if is_local_repo(&r.repo) {
            return false;
        }
        let deny = lock(&self.merge_deny).clone();
        if crate::devjob::cloud::denied_by(&r.repo, &deny).is_some() {
            return false;
        }
        if r.is_cloud() {
            crate::devjob::cloud::merge_decision(
                &r.repo,
                crate::devjob::cloud::asked_merge(&self.notes_root, r),
                &deny,
            ) == crate::devjob::cloud::MergeDecision::AtGreen
        } else {
            r.merges
        }
    }

    /// Whether the land sweep may look at `runs[i]` at all, whatever its pull request says: its
    /// last round reported and it is `reported`, or closed only because its report was archived
    /// (archiving a report must not bury a pull request), and not archived but for its report or its age; it merges ([`HostRuns::lands`]); it is
    /// not held for its review; Jeremy did not close or archive it; its Drafts line is not ticked;
    /// no newer run of its strand item exists; the cap has not sent it to Jeremy since its last
    /// round; its landing has not ended.
    pub(crate) fn land_eligible(&self, runs: &[(PathBuf, RunRecord)], i: usize) -> bool {
        let r = &runs[i].1;
        if !land_status_ok(r)
            || r.round().and_then(|x| x.outcome) != Some(RunStatus::Reported)
            || r.held_for_review()
        {
            return false;
        }
        if let Some(l) = &r.landing {
            if l.ended.is_some() || l.capped_at_round == Some(r.rounds.len() as u32) {
                return false;
            }
        }
        if let Some(step) = r.step() {
            if runs[i + 1..].iter().any(|(_, n)| n.step() == Some(step)) {
                return false;
            }
            if item_ticked(&self.notes_root, step.0, step.1) == Some(true) {
                return false;
            }
        }
        self.lands(r)
    }

    /// Land rounds of `repo` queued or running now, but `except`'s.
    fn lands_in_progress(runs: &[(PathBuf, RunRecord)], repo: &str, except: &str) -> usize {
        runs.iter()
            .filter(|(_, r)| {
                r.run_id != except
                    && r.repo.eq_ignore_ascii_case(repo)
                    && !r.status.is_finished()
                    && land_round_live_kind(r)
            })
            .count()
    }

    /// (d) of the module: every eligible record with no landing yet, once per process, is read
    /// for its pull request (its newest report, wherever the note now lives) and, when it names
    /// one of its repository, marked due. A record from before this sweep is picked up on the
    /// first pass; one with no pull request is not read again until the bridge restarts.
    pub fn backfill_landings(&self) {
        let _gate = lock(&self.gate);
        let runs = self.runs();
        let mut seen = lock(&self.land_seen);
        for (i, (dir, r)) in runs.iter().enumerate() {
            if r.landing.is_some() || !seen.insert(r.run_id.clone()) {
                continue;
            }
            if !self.land_eligible(&runs, i) {
                continue;
            }
            let Some(rel) = r.rounds.iter().rev().find_map(|x| x.report_path.clone()) else {
                continue;
            };
            let at = self.notes_root.join(locate_report(&self.notes_root, &rel));
            let Some(url) = std::fs::read_to_string(at)
                .ok()
                .and_then(|t| run_pull_url(&t, &r.repo))
            else {
                continue;
            };
            let n = r.rounds.len();
            let _ = update_run(dir, |x| {
                if x.landing.is_none() && x.rounds.len() == n {
                    x.landing = Some(Landing::after_round(None, url.clone()));
                }
            });
            eprintln!(
                "jesse-bridge: hostrun {} LAND: {url} named by a report from before the sweep; \
                 checking it",
                r.run_id
            );
        }
    }

    /// The runs a land check is due for now, each with its landing, oldest pull request first
    /// within each repository, at most [`LAND_PER_REPO`] per repository less the land rounds and
    /// checks of it already under way, and at most [`LAND_CHECKS_AT_ONCE`] checks in all.
    fn land_candidates(&self, now: u64) -> Vec<(RunRecord, Landing)> {
        let runs = self.runs();
        let inflight: Vec<(String, String)> = {
            let mut m = lock(&self.land_checks);
            m.retain(|_, (_, h)| !h.is_finished());
            m.iter()
                .map(|(id, (repo, _))| (id.clone(), repo.clone()))
                .collect()
        };
        let mut due: Vec<(String, u64, RunRecord, Landing)> = Vec::new();
        for (i, (_, r)) in runs.iter().enumerate() {
            let Some(l) = r.landing.clone() else {
                continue;
            };
            if inflight.iter().any(|(id, _)| *id == r.run_id) || !l.check_due(now) {
                continue;
            }
            if !self.land_eligible(&runs, i) {
                continue;
            }
            let number = pull_number(&l.url).unwrap_or(u64::MAX);
            due.push((r.repo.to_lowercase(), number, r.clone(), l));
        }
        due.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.cmp(&b.1))
                .then(a.2.run_id.cmp(&b.2.run_id))
        });
        let mut busy: HashMap<String, usize> = HashMap::new();
        let mut out = Vec::new();
        let mut total = inflight.len();
        for (repo, _, r, l) in due {
            if total >= LAND_CHECKS_AT_ONCE {
                break;
            }
            let used = *busy.entry(repo.clone()).or_insert_with(|| {
                Self::lands_in_progress(&runs, &repo, "")
                    + inflight.iter().filter(|(_, x)| *x == repo).count()
            });
            if used >= LAND_PER_REPO {
                continue;
            }
            busy.insert(repo, used + 1);
            total += 1;
            out.push((r, l));
        }
        out
    }

    /// THE LAND STEP of the watcher's pass, after the merge watch: the records from before the
    /// sweep are read once ([`HostRuns::backfill_landings`]), then every run a check is due for
    /// ([`HostRuns::land_candidates`]) gets one on its own task ([`HostRuns::check_land`]). The
    /// pass never waits for one: a `gh` that hangs holds up only its own run.
    pub async fn start_land_checks(self: &Arc<Self>, now: u64) {
        let this = self.clone();
        let picked = tokio::task::spawn_blocking(move || {
            this.backfill_landings();
            this.land_candidates(now)
        })
        .await
        .unwrap_or_default();
        let mut inflight = lock(&self.land_checks);
        for (r, l) in picked {
            let this = self.clone();
            let (id, repo) = (r.run_id.clone(), r.repo.to_lowercase());
            inflight.insert(
                id,
                (
                    repo,
                    tokio::spawn(async move { this.check_land(r, l, now).await }),
                ),
            );
        }
    }

    /// Wait for every land check in flight. For tests, which need a pass's checks to have
    /// answered before they look.
    #[cfg(test)]
    pub async fn land_checks_settled(&self) {
        let task = lock(&self.attention_check).take();
        if let Some(task) = task {
            let _ = task.await;
        }
        loop {
            let handles: Vec<_> = lock(&self.land_checks)
                .drain()
                .map(|(_, (_, h))| h)
                .collect();
            if handles.is_empty() {
                return;
            }
            for h in handles {
                let _ = h.await;
            }
        }
    }

    /// One land check of one run: read its pull request and its base branch's head (off the
    /// gate), decide ([`land_step`]), get what a round needs on disk (off the gate too, it may
    /// read origin), then under the gate read the run again and act only if it is still the run
    /// that was read: still eligible, no round since, the same pull request. A reply or a close
    /// in between wins. A read that fails is logged and asked again in [`LAND_CHECK_EVERY_MS`].
    async fn check_land(self: Arc<Self>, rec: RunRecord, landing: Landing, now: u64) {
        let run_id = rec.run_id.clone();
        let url = landing.url.clone();
        let forge = self.forge.clone();
        let (u, repo) = (url.clone(), rec.repo.clone());
        let this = self.clone();
        let got = tokio::task::spawn_blocking(move || {
            let mut p = forge.pull_landing(&u)?;
            // CI a pause cancelled (DJ87) is pending until its rerun has finished.
            if p.state == PrState::Open && this.ci_held(&repo, &u, p.head_sha.as_deref()) {
                p.ci = CiVerdict::Pending;
                p.unfinished = true;
                p.failing_checks.clear();
            }
            let base = (p.state == PrState::Open).then(|| forge.branch_head(&repo, &p.base));
            // A red pull request against a red `main` (DJ77): whether its failures are all
            // `main`'s ([`super::mainhealth::inherited`]).
            let inherited = (p.state == PrState::Open && p.ci == CiVerdict::Red)
                .then(|| this.inherited_red(&repo, &p, now))
                .flatten();
            Ok::<_, String>((p, base, inherited))
        })
        .await
        .unwrap_or_else(|e| Err(format!("the check task failed: {e}")));
        let checked = rfc(now);
        let n = rec.rounds.len();
        let (p, base, inherited) = match got {
            Ok(x) => x,
            Err(e) => {
                eprintln!(
                    "jesse-bridge: hostrun {run_id}: could not read {url} for its land check \
                     (asking again in {} minutes): {e}",
                    LAND_CHECK_EVERY_MS / 60_000
                );
                let _gate = lock(&self.gate);
                let _ = update_run(&self.settings.run_dir(&run_id), |r| {
                    if r.rounds.len() != n {
                        return;
                    }
                    if let Some(l) = r.landing.as_mut().filter(|l| l.url == url) {
                        l.due = false;
                        l.checked_at = Some(checked.clone());
                        l.verdict = Some("unread".into());
                    }
                });
                return;
            }
        };
        let base_now = match base {
            Some(Ok(sha)) => Some(sha),
            Some(Err(e)) => {
                eprintln!(
                    "jesse-bridge: hostrun {run_id}: could not read {}'s {} head for its land \
                     check: {e}",
                    rec.repo, p.base
                );
                None
            }
            None => None,
        };
        let used = land_rounds_used(&rec);
        // Only the run's own pull request: one whose head is the run's branch. A report that
        // named another (a related one, a part, one from a message or the prompt) ends the
        // landing rather than rounding the run on it.
        let step = match p.head_ref.as_deref() {
            None => LandStep::Wait("unread".into()),
            Some(h) if p.cross_repository => {
                eprintln!(
                    "jesse-bridge: hostrun {run_id} LAND: {url} comes from another repository \
                     (head {h}); not the run's own pull request, not landing it"
                );
                LandStep::Ended(format!(
                    "not the run's own pull request (head {h} in another repository)"
                ))
            }
            Some(h) if h != rec.branch => {
                eprintln!(
                    "jesse-bridge: hostrun {run_id} LAND: {url} is not the run's own pull request \
                     (its head is {h}, the run's branch {}); not landing it",
                    rec.branch
                );
                LandStep::Ended(format!("not the run's own pull request (head {h})"))
            }
            Some(_) => land_step(
                &p,
                &landing,
                used,
                last_land_finished_ms(&rec),
                base_now.as_deref(),
                inherited.as_deref(),
                now,
            ),
        };
        let held_ci =
            p.state == PrState::Open && self.ci_held(&rec.repo, &url, p.head_sha.as_deref());
        // No land round while the fix of `main` has the CI runners, nor on CI a pause holds.
        let step = match step {
            LandStep::Land(_) if held_ci => LandStep::Wait("pending".into()),
            LandStep::Land(_) if self.land_paused(&rec.repo, &url) => {
                LandStep::Wait(super::knownred::PAUSED_VERDICT.into())
            }
            step => step,
        };
        // The checks it waits on `main` for, when that is the step; any other clears them.
        let held_on = inherited
            .clone()
            .filter(|c| step == LandStep::Wait(main_red_verdict(c)));
        // Red only on what `main` fails too: merged past it when all of [`super::knownred`]'s
        // conditions hold, else it waits.
        if held_on.is_some() && self.merges_past_red(&rec.repo) {
            let (this, r, u, seen) = (self.clone(), rec.clone(), url.clone(), p.clone());
            let merged = tokio::task::spawn_blocking(move || {
                this.merge_past_known(&r, &u, &seen, now)
                    .map(|past| this.note_merged_past(&r, &u, &past, now))
            })
            .await
            .unwrap_or_else(|e| Err(format!("the merge task failed: {e}")));
            match merged {
                Ok(push) => return self.send_effects(vec![push]).await,
                Err(why) => eprintln!(
                    "jesse-bridge: hostrun {run_id} LAND: {url} is not merged past main's \
                     failure: {why}"
                ),
            }
        }
        let verdict = verdict_of(&p);
        let this = self.clone();
        let id = run_id.clone();
        let res = tokio::task::spawn_blocking(move || {
            // What a round needs on disk, read off the gate: it may ask origin.
            let prepared = match &step {
                LandStep::Land(_) if used < LAND_ROUND_CAP => Some(this.prepare_round(&rec)),
                _ => None,
            };
            let _gate = lock(&this.gate);
            let runs = this.runs();
            let Some(i) = runs.iter().position(|(_, r)| r.run_id == id) else {
                return LandOutcome::Done;
            };
            let (dir, cur) = (&runs[i].0, &runs[i].1);
            if cur.rounds.len() != n
                || cur.landing.as_ref().map(|l| l.url.as_str()) != Some(url.as_str())
                || !this.land_eligible(&runs, i)
            {
                return LandOutcome::Done;
            }
            let noted = |l: &mut Landing| {
                l.due = false;
                l.checked_at = Some(checked.clone());
                l.verdict = Some(verdict.clone());
                if p.ci == CiVerdict::Pending && p.state == PrState::Open {
                    if l.head_sha != p.head_sha || l.pending_since.is_none() {
                        l.pending_since = Some(checked.clone());
                    }
                } else {
                    l.pending_since = None;
                }
                l.head_sha = p.head_sha.clone();
                l.main_red = held_on.clone();
            };
            // The run goes to Jeremy with `line` first, once: the push goes out only when the
            // record says so on disk, so a write that fails sends nothing and the next check
            // decides again. A run closed or archived only for its report or its age shows as an
            // open question again.
            let to_jeremy = |line: String, failures: Option<u32>| {
                let written = update_run(dir, |r| {
                    r.status = RunStatus::NeedsYou;
                    r.closed_reason = None;
                    r.closed_at = None;
                    r.archived_at = None;
                    r.archived_reason = None;
                    let rounds = r.rounds.len() as u32;
                    if let Some(l) = r.landing.as_mut() {
                        noted(l);
                        l.capped_at_round = Some(rounds);
                        l.stopped = Some(line.clone());
                        if let Some(f) = failures {
                            l.prepare_failures = f;
                        }
                    }
                    r.note_attention(now, &line, Some(url.clone()));
                });
                match written {
                    Ok(_) => {
                        eprintln!("jesse-bridge: hostrun {id} {line}");
                        LandOutcome::Capped
                    }
                    Err(e) => {
                        eprintln!(
                            "jesse-bridge: hostrun {id}: could not record that it needs Jeremy \
                             (deciding again at the next check): {e}"
                        );
                        LandOutcome::Done
                    }
                }
            };
            match step {
                LandStep::Ended(how) => {
                    let _ = update_run(dir, |r| {
                        if let Some(l) = r.landing.as_mut() {
                            noted(l);
                            l.ended = Some(how.clone());
                        }
                    });
                    eprintln!("jesse-bridge: hostrun {id} LAND: {url} {how}; nothing more to do");
                    LandOutcome::Done
                }
                LandStep::Wait(v) => {
                    let _ = update_run(dir, |r| {
                        if let Some(l) = r.landing.as_mut() {
                            noted(l);
                            l.verdict = Some(v.clone());
                        }
                    });
                    if held_on.is_some() {
                        eprintln!(
                            "jesse-bridge: hostrun {id} LAND: {url} waits for main ({v}); no land \
                             round"
                        );
                    }
                    LandOutcome::Done
                }
                LandStep::Land(_) if used >= LAND_ROUND_CAP => {
                    to_jeremy(land_cap_line(&url, &verdict), None)
                }
                LandStep::Land(need) => {
                    if Self::lands_in_progress(&runs, &cur.repo, &id) >= LAND_PER_REPO {
                        // Every slot of the repository is taken: due again at the next pass.
                        return LandOutcome::Done;
                    }
                    if this.land_paused(&cur.repo, &url) {
                        // A pause began since the check: the pull request is due when it ends.
                        return LandOutcome::Done;
                    }
                    let note = match prepared {
                        Some(Ok(note)) => note,
                        Some(Err(e)) => {
                            eprintln!(
                                "jesse-bridge: hostrun {id}: its land round could not be queued \
                                 (trying again in {} minutes): {}",
                                LAND_CHECK_EVERY_MS / 60_000,
                                e.message()
                            );
                            // A round that cannot be prepared this many checks in a row never
                            // will be by itself: Jeremy hears, rather than a check every ten
                            // minutes for ever.
                            let failures =
                                cur.landing.as_ref().map_or(0, |l| l.prepare_failures) + 1;
                            if failures >= LAND_ROUND_CAP {
                                return to_jeremy(
                                    land_unprepared_line(&url, e.message()),
                                    Some(failures),
                                );
                            }
                            let _ = update_run(dir, |r| {
                                if let Some(l) = r.landing.as_mut() {
                                    noted(l);
                                    l.prepare_failures = failures;
                                }
                            });
                            return LandOutcome::Done;
                        }
                        None => None,
                    };
                    let minutes = this.land_round_agent_minutes();
                    let text = land_text_within(need, &url, &p.base, cur.is_cloud(), minutes);
                    let base_sha = base_now.clone();
                    match this.queue_round_prepared(cur, &text, Some(AUTO_LAND), note, |r, _| {
                        // The budget is fixed when the round is queued: a later change of the
                        // key, or a deploy, never shortens a round already queued or running.
                        if let Some(x) = r.round_mut() {
                            x.agent_budget_minutes = Some(minutes);
                        }
                        // A land round brings an archived run back to the list: it is moving.
                        r.archived_at = None;
                        r.archived_reason = None;
                        if let Some(l) = r.landing.as_mut() {
                            noted(l);
                            l.prepare_failures = 0;
                            l.base_sha = base_sha.clone();
                        }
                    }) {
                        Ok(_) => {
                            eprintln!(
                                "jesse-bridge: hostrun {id} LAND round {} of {LAND_ROUND_CAP} \
                                 for {url} ({verdict})",
                                used + 1
                            );
                            LandOutcome::Queued
                        }
                        Err(e) => {
                            eprintln!(
                                "jesse-bridge: hostrun {id}: its land round could not be queued: \
                                 {}",
                                e.message()
                            );
                            LandOutcome::Done
                        }
                    }
                }
            }
        })
        .await
        .unwrap_or(LandOutcome::Done);
        match res {
            LandOutcome::Done => {}
            LandOutcome::Queued => {
                let effects = self.pump_blocking().await;
                self.send_effects(effects).await;
                self.wake();
            }
            LandOutcome::Capped => self.alert_now(now).await,
        }
    }
}
