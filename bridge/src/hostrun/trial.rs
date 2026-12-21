//! The reserved pool trial (DJ74): what `devjob_list` reports per cloud pool while a pool sets
//! `land_rounds_only`, from the rounds the run records already keep. No store of its own: each
//! cloud round a slot takes names its pool ([`Round::pool`]) and, while the trial is on, its kind
//! ([`Round::kind`]); with its `queued_at`, `started_at` and `finished_at` that is every number.

use super::*;

const MINUTE_MS: u64 = 60 * 1000;

/// One pool's numbers over one window ([`pool_trial`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PoolTrial {
    /// Jobs a slot of the pool took in the window, of every kind.
    pub jobs_started: usize,
    /// Of those, rounds finishing work on an open pull request ([`CloudJobKind::Round`]).
    pub rounds_started: usize,
    /// The median of those rounds' waits, from queued to taken. `None` with no round.
    pub median_round_wait_secs: Option<u64>,
    /// The longest of those waits.
    pub longest_round_wait_secs: Option<u64>,
    /// A `land_rounds_only` pool's slot minutes with no Job on them in the window: what the
    /// reserve costs. `None` for a pool that is not reserved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_minutes: Option<u64>,
}

/// One cloud Job of a round, as the trial reads it: an earlier attempt, or the current one.
struct Span<'a> {
    pool: Option<&'a str>,
    kind: Option<CloudJobKind>,
    queued: Option<u64>,
    start: Option<u64>,
    end: Option<u64>,
}

/// Every cloud Job of round `x`, oldest first: its kept attempts ([`Round::attempts`]), then its
/// current one.
fn spans(x: &Round) -> impl Iterator<Item = Span<'_>> {
    let earlier = x.attempts.iter().map(|a| Span {
        pool: a.pool.as_deref(),
        kind: a.kind,
        queued: ms_of(&a.queued_at),
        start: ms_of(&a.started_at),
        end: ms_of(&a.finished_at),
    });
    let current = Span {
        pool: x.pool.as_deref(),
        kind: x.kind,
        queued: ms_of(&x.attempt_queued_at()),
        start: ms_opt(&x.started_at),
        end: ms_opt(&x.finished_at),
    };
    earlier.chain(std::iter::once(current))
}

/// Pool `pool`'s numbers over `[from, now]`: the Jobs its slots took in the window (a Job with a
/// kind, so taken while the trial was on; a round taken again counts each of its Jobs on the
/// pool it ran on), the waits of its rounds (a retry's from when it was queued again), and, for
/// a `reserved` pool of `slots` slots, the slot minutes no Job held. A Job holds its slot from
/// its start to its end, or to `now` while it runs, whichever part falls in the window.
pub fn pool_trial(
    runs: &[RunRecord],
    pool: &str,
    slots: usize,
    reserved: bool,
    from: u64,
    now: u64,
) -> PoolTrial {
    let mut out = PoolTrial::default();
    let mut waits: Vec<u64> = Vec::new();
    let mut busy_ms: u64 = 0;
    for s in runs.iter().flat_map(|r| &r.rounds).flat_map(spans) {
        if s.pool != Some(pool) {
            continue;
        }
        let Some(start) = s.start else {
            continue;
        };
        let end = s.end.unwrap_or(now).min(now);
        busy_ms += end.saturating_sub(start.max(from));
        let Some(kind) = s.kind.filter(|_| (from..=now).contains(&start)) else {
            continue;
        };
        out.jobs_started += 1;
        if kind == CloudJobKind::Round {
            out.rounds_started += 1;
            waits.push(start.saturating_sub(s.queued.unwrap_or(start)) / 1000);
        }
    }
    waits.sort_unstable();
    out.median_round_wait_secs = median(&waits);
    out.longest_round_wait_secs = waits.last().copied();
    if reserved {
        let span = (slots as u64).saturating_mul(now.saturating_sub(from));
        out.idle_minutes = Some(span.saturating_sub(busy_ms) / MINUTE_MS);
    }
    out
}

/// The median of `sorted`: its middle value, or the mean of its two middle values.
fn median(sorted: &[u64]) -> Option<u64> {
    let n = sorted.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(sorted[n / 2]),
        _ => Some((sorted[n / 2 - 1] + sorted[n / 2]) / 2),
    }
}

/// The two windows `devjob_list` shows per pool: the last 24 hours (from `since` when the trial
/// is younger) and since the trial began.
pub fn pool_trial_json(
    runs: &[RunRecord],
    pool: &str,
    slots: usize,
    reserved: bool,
    since: u64,
    now: u64,
) -> serde_json::Value {
    let day = now.saturating_sub(24 * 60 * MINUTE_MS).max(since);
    serde_json::json!({
        "land_rounds_only": reserved,
        "since": rfc(since),
        "last_24h": pool_trial(runs, pool, slots, reserved, day, now),
        "since_on": pool_trial(runs, pool, slots, reserved, since, now),
    })
}
