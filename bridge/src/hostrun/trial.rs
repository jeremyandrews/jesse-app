//! The reserved pool trial (DJ74): what `devjob_list` reports per cloud pool while a pool sets
//! `land_rounds_only`, from the rounds the run records already keep.

use super::*;

/// One pool's numbers over one window ([`pool_trial`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PoolTrial {
    pub jobs_started: usize,
    pub rounds_started: usize,
    pub median_round_wait_secs: Option<u64>,
    pub longest_round_wait_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_minutes: Option<u64>,
}

/// Pool `pool`'s numbers over `[from, now]`.
pub fn pool_trial(
    _runs: &[RunRecord],
    _pool: &str,
    _slots: usize,
    _reserved: bool,
    _from: u64,
    _now: u64,
) -> PoolTrial {
    PoolTrial::default()
}
