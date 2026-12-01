//! **PACING** (DJ43): start no new work on a Claude account whose five hour or seven day
//! window is nearly used, and start again by itself at the window's reset.
//!
//! The reactive holds (the Studio's `Paused` runs, the cloud's [`super::CloudLimit`]) find the
//! limit by hitting it, often mid round. Pacing looks first: before the Studio's queue starts
//! a run or a round, and before the cloud's pass takes a run for a Job, it reads the account's
//! latest windows ([`crate::quota::QuotaSnapshot`]) and, when `five_hour` is at or above
//! `[devjob] pace_five_hour_pct` or `seven_day` at or above `pace_seven_day_pct`, holds every
//! new start on that account until the window's `resetsAt`. A round already running is never
//! touched: pacing decides starts only.
//!
//! A held run stays `queued` with `waiting_for` [`WAITING_PACING`] and `resume_at` the reset.
//! The reactive Studio hold says `limit`, the cloud's `cloud limit`: three words, three holds,
//! and lifting one never touches a record another holds.
//!
//! **Freshness.** A snapshot older than [`PACE_STALE_MS`] is refreshed with one usage request
//! before a start decision, never more than one request per account per
//! [`PACE_REQUEST_FLOOR_MS`], and none while nothing waits to start on the account. At the
//! reset the hold asks once more before it lets work go. **Blind.** An account whose usage
//! cannot be read (no reader, an error, a rate limit, an expired login) is not held: work
//! starts as before, and the log says once an hour that pacing is blind.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use crate::quota::QuotaSnapshot;

/// `waiting_for` of a queued run pacing holds.
pub const WAITING_PACING: &str = "limit (pacing)";
/// `[devjob] pace_five_hour_pct`'s default.
pub const DEFAULT_FIVE_HOUR_PCT: f64 = 85.0;
/// `[devjob] pace_seven_day_pct`'s default.
pub const DEFAULT_SEVEN_DAY_PCT: f64 = 95.0;
/// A snapshot older than this is refreshed before a start decision.
pub const PACE_STALE_MS: u64 = 10 * 60 * 1000;
/// At most one usage request per account in this long.
pub const PACE_REQUEST_FLOOR_MS: u64 = 5 * 60 * 1000;
/// How often the log says pacing is blind for an account.
pub const PACE_BLIND_LOG_MS: u64 = 60 * 60 * 1000;
/// The push when pacing starts holding an account.
pub const PACED_TITLE: &str = "Runs paced";
/// The push when held work starts again after any limit hold, pacing or reactive.
pub const RESUMED_TITLE: &str = "Runs resumed";

/// The window ids the usage endpoint and the `rate_limit_event` name.
pub const FIVE_HOUR: &str = "five_hour";
pub const SEVEN_DAY: &str = "seven_day";

/// A Claude account work starts on. Each is paced on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PaceAccount {
    /// The Studio's own `claude` login: every Studio round, and every review by a model on the
    /// `claude-code` harness.
    Studio,
    /// The cloud agent's token: every cloud Job.
    Cloud,
}

impl PaceAccount {
    /// How a push and the log name it.
    pub fn label(self) -> &'static str {
        match self {
            PaceAccount::Studio => "The Studio's Claude account",
            PaceAccount::Cloud => "The cloud's Claude account",
        }
    }
}

/// `[devjob] pace_five_hour_pct` and `pace_seven_day_pct`, 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaceSettings {
    pub five_hour_pct: f64,
    pub seven_day_pct: f64,
}

impl Default for PaceSettings {
    fn default() -> Self {
        PaceSettings {
            five_hour_pct: DEFAULT_FIVE_HOUR_PCT,
            seven_day_pct: DEFAULT_SEVEN_DAY_PCT,
        }
    }
}

impl PaceSettings {
    /// Why these may not boot, by name.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (key, v) in [
            ("pace_five_hour_pct", self.five_hour_pct),
            ("pace_seven_day_pct", self.seven_day_pct),
        ] {
            if !(v > 0.0 && v <= 100.0) {
                out.push(format!(
                    "[devjob] {key} = {v} is not a percentage above 0 and at most 100"
                ));
            }
        }
        out
    }

    fn threshold(&self, window: &str) -> Option<f64> {
        match window {
            FIVE_HOUR => Some(self.five_hour_pct),
            SEVEN_DAY => Some(self.seven_day_pct),
            _ => None,
        }
    }
}

/// Why pacing holds an account, and until when.
#[derive(Debug, Clone, PartialEq)]
pub struct PaceHold {
    /// [`FIVE_HOUR`] or [`SEVEN_DAY`].
    pub window: String,
    /// 0 to 100.
    pub used_percent: f64,
    /// The window's reset, epoch milliseconds.
    pub until_ms: u64,
}

impl PaceHold {
    /// The "Runs paced" push's body.
    pub fn push_body(&self, account: PaceAccount, now: u64) -> String {
        let window = match self.window.as_str() {
            FIVE_HOUR => "5 hour",
            SEVEN_DAY => "7 day",
            other => other,
        };
        format!(
            "{} at {:.0}% of its {window} window, starting again at {}",
            account.label(),
            self.used_percent,
            super::local_clock(self.until_ms, now)
        )
    }
}

/// The hold `snap` calls for at `now`: a paced window at or above its threshold whose reset is
/// still ahead; of two, the one that resets later. A window already reset, or one that names
/// no reset, holds nothing.
pub fn pace_verdict(snap: &QuotaSnapshot, s: &PaceSettings, now: u64) -> Option<PaceHold> {
    snap.windows
        .iter()
        .filter_map(|w| {
            let threshold = s.threshold(&w.id)?;
            let until = u64::try_from(w.resets_at_ms?).ok()?;
            (until > now && w.used_percent >= threshold).then(|| PaceHold {
                window: w.id.clone(),
                used_percent: w.used_percent,
                until_ms: until,
            })
        })
        .max_by_key(|h| h.until_ms)
}

/// Reads one account's usage: the bridge's [`crate::quota::QuotaStore`] for the Studio's login,
/// or a test's.
pub trait UsageReader: Send + Sync {
    /// The latest snapshot known, with no request.
    fn latest(&self) -> Option<QuotaSnapshot>;
    /// One usage request, and the snapshot it returned. `Err` (content free) when the usage
    /// could not be read.
    fn refresh(
        &self,
        now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<QuotaSnapshot, String>> + Send + '_>>;
}

/// The bridge's reader of the Studio's own Claude login: the same store, request and token
/// handling `GET /jesse/usage` and `claude-usage` use. No token is read here.
pub struct StudioUsage {
    pub quota: std::sync::Arc<crate::quota::QuotaStore>,
    pub cfg: std::sync::Arc<crate::Config>,
}

impl UsageReader for StudioUsage {
    fn latest(&self) -> Option<QuotaSnapshot> {
        self.quota
            .get(crate::quota::QuotaScopeId::ClaudeSubscription)
    }

    fn refresh(
        &self,
        now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<QuotaSnapshot, String>> + Send + '_>> {
        Box::pin(async move {
            let scope = crate::quota::QuotaScopeId::ClaudeSubscription;
            if self
                .quota
                // Forced: pacing already keeps to one request per account in five minutes, and
                // the store's own TTL (`[quota]`, two minutes by default, possibly longer) must
                // not stand in for the request a stale reading or a reset calls for.
                .ensure_fresh(scope, &self.cfg, true, now_ms as i64)
                .await
            {
                return self.latest().ok_or_else(|| "no snapshot".to_string());
            }
            // Not asked: the store's own clock found its data recent (a turn just reported
            // it), or a rate limit's backoff is on. Recent data without an error still answers.
            match self.latest() {
                Some(s)
                    if s.error.is_none()
                        && now_ms.saturating_sub(s.fetched_at_ms.max(0) as u64) < PACE_STALE_MS =>
                {
                    Ok(s)
                }
                Some(s) => Err(s.error.unwrap_or_else(|| "usage not read".to_string())),
                None => Err("usage not read".to_string()),
            }
        })
    }
}

/// One account's pacing, in memory. A restart forgets it, and the next decision reads the
/// account again: the held records say [`WAITING_PACING`] on disk, so nothing is lost.
#[derive(Debug, Default, Clone)]
pub struct AccountPace {
    pub hold: Option<PaceHold>,
    /// The last usage request, made or failed.
    pub last_request_ms: Option<u64>,
    /// The last "pacing is blind" line.
    pub blind_logged_ms: Option<u64>,
    /// Whether this hold's "Runs paced" push went.
    pub pushed: bool,
    /// When the reading that decided the hold was taken (epoch ms): only a newer one, arrived
    /// on its own, may end the hold before its reset.
    pub decided_at_ms: Option<i64>,
    /// Whether records a hold from before a restart left marked were swept once already.
    pub swept: bool,
}

/// Every account's pacing.
#[derive(Debug, Default)]
pub struct PaceState {
    pub accounts: HashMap<PaceAccount, AccountPace>,
}

/// The snapshot a decision may use at `now`: `latest` when fresh; otherwise `Refresh` when a
/// request is allowed, or `Blind` when it is not.
#[derive(Debug, Clone, PartialEq)]
pub enum Freshness {
    Fresh(QuotaSnapshot),
    Refresh,
    Blind,
}

/// Whether the account's latest snapshot will do at `now`, or needs one request. A hold whose
/// reset has come needs one too (the gate rechecks at the reset).
pub fn freshness(latest: Option<QuotaSnapshot>, acct: &AccountPace, now: u64) -> Freshness {
    let at_reset = acct.hold.as_ref().is_some_and(|h| h.until_ms <= now);
    // A snapshot that holds only a failure (no window was ever read) is no reading at all.
    let fresh = latest.filter(|s| {
        !(s.error.is_some() && s.windows.is_empty())
            && now.saturating_sub(s.fetched_at_ms.max(0) as u64) < PACE_STALE_MS
    });
    match fresh {
        Some(s) if !at_reset => Freshness::Fresh(s),
        _ if acct
            .last_request_ms
            .is_none_or(|t| now.saturating_sub(t) >= PACE_REQUEST_FLOOR_MS) =>
        {
            Freshness::Refresh
        }
        _ => Freshness::Blind,
    }
}
