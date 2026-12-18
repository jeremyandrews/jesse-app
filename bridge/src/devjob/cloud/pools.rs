//! **CLOUD POOLS** (DJ55): any number of named pools on kc1, each its own namespace, its own
//! Kubernetes Secret (so its own Claude account), its own slots, its own usage limit hold and
//! its own daily cost cap.
//!
//! `[devjob.cloud]` is the base table and pool [`MAIN_POOL`]. Each `[devjob.cloud.pools.<name>]`
//! is a partial table overlaid on it ([`CloudPools::from_toml`]): a key it does not set is the
//! base's, except `ledger`, which defaults to a file of the pool's own so its cap counts its own
//! spend. With no pool table the bridge has exactly the one pool it always had, and every Job,
//! decision, path and message is what it was; the tools' JSON gains `pool` keys only.
//!
//! The burst workers are shared: one kc-burst, one node pool, one Job per worker whatever its
//! namespace. So a pool may not size, price or time them differently from the base
//! ([`SHARED_WORKER_KEYS`]); pool `main`'s server plans them for every pool. The keys that
//! apply to every run, whichever pool takes it, are shared the same way ([`BRIDGE_WIDE_KEYS`]).

use super::*;

/// The base pool: `[devjob.cloud]` itself.
pub const MAIN_POOL: &str = "main";
/// The default `secret`: the Secret pool `main` has always read.
pub const DEFAULT_SECRET: &str = "jesse-dev-agent-keys";
/// The keys every pool shares with the base, because they describe the burst workers, which
/// all pools share.
pub const SHARED_WORKER_KEYS: [&str; 7] = [
    "kc_burst",
    "kc_burst_config",
    "burst_size",
    "burst_ttl_minutes",
    "idle_minutes",
    "worker_life_minutes",
    "hourly_cost_eur",
];
/// The keys every pool shares with the base because they apply to every cloud run, whichever
/// pool takes it: what a start is told before a pool takes it, and the overflow agents and
/// their credential retry.
pub const BRIDGE_WIDE_KEYS: [&str; 9] = [
    "merge_deny",
    "max_timeout_minutes",
    "overflow_agents",
    "credential_retry_minutes",
    "image_repository",
    "image_source_repo",
    "image_workflow",
    "image_poll_minutes",
    "image_auto",
];

/// `[devjob.cloud.pools]`, in config order: a map visitor keeps the order the deserializer
/// reads the tables in, which for TOML text is the order they are written.
pub fn ordered_pools<'de, D>(d: D) -> Result<Vec<(String, CloudToml)>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Vec<(String, CloudToml)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a table of pool tables")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some((k, v)) = m.next_entry::<String, CloudToml>()? {
                out.push((k, v));
            }
            Ok(out)
        }
    }
    d.deserialize_map(V)
}

/// Whether `name` may name a pool: a lowercase DNS label (1 to 63 of `a-z`, `0-9` and `-`, not
/// starting or ending with `-`), and not [`MAIN_POOL`], which is `[devjob.cloud]` itself.
pub fn valid_pool_name(name: &str) -> bool {
    name != MAIN_POOL
        && (1..=63).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// A pool's own default ledger: beside pool `main`'s, named for the pool.
pub fn default_pool_ledger(name: &str, home: &str) -> PathBuf {
    Path::new(home).join(format!(".jesse-bridge/devjob-cloud-ledger-{name}.json"))
}

/// One pool: its name and its settings, resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudPool {
    pub name: String,
    pub settings: CloudSettings,
}

/// Every pool, `main` first and the rest in config order, and what was wrong with the tables
/// themselves (checked with the rest by [`CloudPools::problems`]).
#[derive(Debug, Clone, PartialEq)]
pub struct CloudPools {
    pub pools: Vec<CloudPool>,
    /// Problems only the raw tables show: a pool table inside a pool table.
    pub errors: Vec<String>,
}

impl Default for CloudPools {
    fn default() -> Self {
        CloudPools::from_toml(None, "")
    }
}

/// `p` over `base`: every key `p` sets, else the base's. `ledger` is never inherited (two pools
/// on one ledger would share one cap), nor are nested pools.
fn overlay(base: &CloudToml, p: CloudToml) -> CloudToml {
    let b = base.clone();
    CloudToml {
        enabled: b.enabled,
        kubeconfig: p.kubeconfig.or(b.kubeconfig),
        namespace: p.namespace.or(b.namespace),
        image: p.image.or(b.image),
        image_pin: p.image_pin.or(b.image_pin),
        image_repository: p.image_repository.or(b.image_repository),
        image_source_repo: p.image_source_repo.or(b.image_source_repo),
        image_workflow: p.image_workflow.or(b.image_workflow),
        image_poll_minutes: p.image_poll_minutes.or(b.image_poll_minutes),
        image_auto: p.image_auto.or(b.image_auto),
        max_concurrent: p.max_concurrent.or(b.max_concurrent),
        kc_burst: p.kc_burst.or(b.kc_burst),
        burst_size: p.burst_size.or(b.burst_size),
        burst_ttl_minutes: p.burst_ttl_minutes.or(b.burst_ttl_minutes),
        idle_minutes: p.idle_minutes.or(b.idle_minutes),
        agent_idle_minutes: p.agent_idle_minutes.or(b.agent_idle_minutes),
        daily_cost_cap_eur: p.daily_cost_cap_eur.or(b.daily_cost_cap_eur),
        hourly_cost_eur: p.hourly_cost_eur.or(b.hourly_cost_eur),
        job_memory_gi: p.job_memory_gi.or(b.job_memory_gi),
        job_memory_request_gi: p.job_memory_request_gi.or(b.job_memory_request_gi),
        job_cpu: p.job_cpu.or(b.job_cpu),
        job_cpu_request: p.job_cpu_request.or(b.job_cpu_request),
        services: p.services.or(b.services),
        merge_deny: if p.merge_deny.is_empty() {
            b.merge_deny
        } else {
            p.merge_deny
        },
        ledger: p.ledger,
        max_timeout_minutes: p.max_timeout_minutes.or(b.max_timeout_minutes),
        worker_life_minutes: p.worker_life_minutes.or(b.worker_life_minutes),
        max_continuations: p.max_continuations.or(b.max_continuations),
        kc_burst_config: p.kc_burst_config.or(b.kc_burst_config),
        overflow_agents: p.overflow_agents.or(b.overflow_agents),
        credential_retry_minutes: p.credential_retry_minutes.or(b.credential_retry_minutes),
        secret: p.secret.or(b.secret),
        model: p.model.or(b.model),
        // A pool's own: inherited, it would reserve every pool and leave no slot for a new run.
        land_rounds_only: p.land_rounds_only,
        pools: Vec::new(),
    }
}

/// A pool's table name, as its messages say it.
pub fn pool_table(name: &str) -> String {
    if name == MAIN_POOL {
        "[devjob.cloud]".to_string()
    } else {
        format!("[devjob.cloud.pools.{name}]")
    }
}

impl CloudPools {
    /// `[devjob.cloud]` and its pool tables, resolved. Pool `main` is exactly what
    /// [`CloudSettings::from_toml`] makes of the base table.
    pub fn from_toml(t: Option<CloudToml>, home: &str) -> CloudPools {
        let mut base = t.unwrap_or_default();
        let tables = std::mem::take(&mut base.pools);
        let mut pools = vec![CloudPool {
            name: MAIN_POOL.to_string(),
            settings: CloudSettings::from_toml(Some(base.clone()), home),
        }];
        let mut errors = Vec::new();
        for (name, mut table) in tables {
            if !table.pools.is_empty() {
                errors.push(format!(
                    "{} may not have pools of its own",
                    pool_table(&name)
                ));
                table.pools.clear();
            }
            let own_ledger = table.ledger.is_some();
            let mut settings = CloudSettings::from_toml(Some(overlay(&base, table)), home);
            if !own_ledger {
                settings.ledger = default_pool_ledger(&name, home);
            }
            settings.pool = name.clone();
            pools.push(CloudPool { name, settings });
        }
        CloudPools { pools, errors }
    }

    /// The base pool's settings: `[devjob.cloud]`.
    pub fn main(&self) -> &CloudSettings {
        &self.pools[0].settings
    }

    /// Every pool's name, in order.
    pub fn names(&self) -> Vec<String> {
        self.pools.iter().map(|p| p.name.clone()).collect()
    }

    /// The pool named `name`.
    pub fn get(&self, name: &str) -> Option<&CloudPool> {
        self.pools.iter().find(|p| p.name == name)
    }

    /// All the cloud's slots: the sum of the pools'.
    pub fn total_slots(&self) -> usize {
        self.pools.iter().map(|p| p.settings.max_concurrent).sum()
    }

    /// The warnings the config earns without being refused: one
    /// [`channel::IMAGE_IGNORED_WARNING`] when any table still names `image`, however many do.
    /// Logged once at startup and shown in `devjob_list`.
    pub fn warnings(&self) -> Vec<String> {
        let ignored = self.pools.iter().any(|p| p.settings.image_ignored);
        if !self.main().enabled || !ignored {
            return Vec::new();
        }
        vec![channel::IMAGE_IGNORED_WARNING.to_string()]
    }

    /// Whether any pool follows the image channel (has no `image_pin`).
    pub fn any_unpinned(&self) -> bool {
        self.pools.iter().any(|p| p.settings.image_pin.is_none())
    }

    /// What is wrong with the pools as a set, from the config alone: names, a namespace or a
    /// Secret two pools share, a ledger two pools share, a worker key a pool changes, and
    /// [`Self::errors`]. Nothing here reads a file.
    pub fn structure_problems(&self) -> Vec<String> {
        let mut out = self.errors.clone();
        let main = self.main();
        // Pool main reserved would leave a new run no slot it is sure of (DJ74).
        if main.land_rounds_only {
            out.push(
                "[devjob.cloud] land_rounds_only may be set only in a pool table: pool main takes \
                 every new run"
                    .to_string(),
            );
        }
        for p in self.pools.iter().skip(1) {
            if !valid_pool_name(&p.name) {
                out.push(format!(
                    "[devjob.cloud.pools] {:?} is not a pool name: a lowercase DNS label (a-z, \
                     0-9 and -, at most 63), and not main, which is [devjob.cloud] itself",
                    p.name
                ));
            }
            let s = &p.settings;
            let same = [
                ("kc_burst", s.kc_burst == main.kc_burst),
                ("kc_burst_config", s.kc_burst_config == main.kc_burst_config),
                ("burst_size", s.burst_size == main.burst_size),
                (
                    "burst_ttl_minutes",
                    s.burst_ttl_minutes == main.burst_ttl_minutes,
                ),
                ("idle_minutes", s.idle_minutes == main.idle_minutes),
                (
                    "worker_life_minutes",
                    s.worker_life_minutes == main.worker_life_minutes,
                ),
                ("hourly_cost_eur", s.hourly_cost_eur == main.hourly_cost_eur),
            ];
            for (key, ok) in same {
                if !ok {
                    out.push(format!(
                        "{} {key} must be [devjob.cloud]'s: every pool shares the burst workers",
                        pool_table(&p.name)
                    ));
                }
            }
            // What a run is told when it is queued, before any pool takes it, and what decides
            // its overflow agent: one value for the cloud, or the answer could change with the
            // pool that takes it.
            let bridge_wide = [
                ("merge_deny", s.merge_deny == main.merge_deny),
                (
                    "max_timeout_minutes",
                    s.max_timeout_minutes == main.max_timeout_minutes,
                ),
                ("overflow_agents", s.overflow_agents == main.overflow_agents),
                (
                    "credential_retry_minutes",
                    s.credential_retry_minutes == main.credential_retry_minutes,
                ),
                // One image channel serves every pool: a pool may pin, not follow another.
                (
                    "image_repository",
                    s.image_repository == main.image_repository,
                ),
                (
                    "image_source_repo",
                    s.image_source_repo == main.image_source_repo,
                ),
                ("image_workflow", s.image_workflow == main.image_workflow),
                (
                    "image_poll_minutes",
                    s.image_poll_minutes == main.image_poll_minutes,
                ),
                ("image_auto", s.image_auto == main.image_auto),
            ];
            for (key, ok) in bridge_wide {
                if !ok {
                    out.push(format!(
                        "{} {key} must be [devjob.cloud]'s: it applies to every pool",
                        pool_table(&p.name)
                    ));
                }
            }
            if s.max_concurrent == 0 {
                out.push(format!(
                    "{} max_concurrent must be at least 1",
                    pool_table(&p.name)
                ));
            }
        }
        for (i, a) in self.pools.iter().enumerate() {
            for b in self.pools.iter().skip(i + 1) {
                let (x, y) = (&a.settings, &b.settings);
                if x.namespace == y.namespace {
                    out.push(format!(
                        "pools {} and {} share namespace {:?}: each pool needs its own",
                        a.name, b.name, x.namespace
                    ));
                }
                if x.namespace == y.namespace && x.secret == y.secret {
                    out.push(format!(
                        "pools {} and {} share Secret {:?} in namespace {:?}: one Claude account \
                         would be two pools",
                        a.name, b.name, x.secret, x.namespace
                    ));
                }
                if x.ledger == y.ledger {
                    out.push(format!(
                        "pools {} and {} share ledger {}: each pool's cost cap needs its own",
                        a.name,
                        b.name,
                        x.ledger.display()
                    ));
                }
            }
        }
        out
    }

    /// Why the cloud may not boot: each pool's own [`CloudSettings::problems`], under its own
    /// table's name, then [`Self::structure_problems`]. Pool `main`'s are today's words. Empty
    /// when `[devjob.cloud]` is off.
    pub fn problems(&self, devjob_enabled: bool) -> Vec<String> {
        let main = self.main().problems(devjob_enabled);
        let mut out = main.clone();
        for p in self.pools.iter().skip(1) {
            // A pool repeats the base's own problems; only what is its own is new.
            let table = pool_table(&p.name);
            for m in p.settings.problems(devjob_enabled) {
                if !main.contains(&m) {
                    out.push(m.replace("[devjob.cloud]", &table));
                }
            }
        }
        if self.main().enabled {
            for m in self.structure_problems() {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
        }
        out
    }
}

/// The Job extras a pool's settings give a cloud run: what [`super::super::build_cloud_job`]
/// writes from config, the pool's Secret among them.
pub fn job_extras(
    s: &CloudSettings,
    run_id: &str,
    merge: MergeDecision,
    chain: Option<ChainExtras>,
    review: Option<ReviewMode>,
) -> CloudJobExtras {
    CloudJobExtras {
        run_id: run_id.to_string(),
        merge,
        merge_deny: s.merge_deny_env(),
        resources: s.job_resources(),
        services: s.services,
        agent_idle_minutes: s.agent_idle_minutes,
        chain,
        review,
        secret: s.secret.clone(),
        claude_model: s.model.clone(),
    }
}

// ---- PLACEMENT -------------------------------------------------------------------------------

/// One pool, as placement sees it this pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolLoad {
    /// Its slots less its active and queued Jobs.
    pub free: usize,
    /// Its account's usage limit hold is on: it takes only the hold's probe.
    pub held: bool,
    /// A worker can be had for it: an idle one, or a new one its own cost cap admits.
    pub under_cap: bool,
    /// `land_rounds_only` (DJ74): it takes only rounds of runs with an open pull request.
    pub reserved: bool,
}

/// Where a queued `host: "cloud"` run may go, best first, as indices into `pools`: each pool
/// with a free slot, not on a limit hold and under its cost cap; the one with the most free
/// slots first, ties in config order. Empty: the run stays queued.
///
/// A `land_rounds_only` pool (DJ74) is offered first, in config order: it takes only a round
/// of a run with an open pull request, so a queued round lands there before it takes a slot a
/// new run could use, and a new run passes it over to the pools after it. With no reserved
/// pool the order is exactly the one above.
pub fn placement_order(pools: &[PoolLoad]) -> Vec<usize> {
    let mut out: Vec<usize> = (0..pools.len())
        .filter(|&i| {
            let p = pools[i];
            p.free > 0 && !p.held && p.under_cap
        })
        .collect();
    out.sort_by_key(|&i| {
        let p = pools[i];
        (
            !p.reserved,
            std::cmp::Reverse(if p.reserved { 0 } else { p.free }),
        )
    });
    out
}

/// The order the drain offers pools a run: [`placement_order`], then each held pool with a free
/// slot under its cap, in config order, for its hold's probe alone.
pub fn drain_order(pools: &[PoolLoad]) -> Vec<usize> {
    let mut out = placement_order(pools);
    out.extend((0..pools.len()).filter(|&i| {
        let p = pools[i];
        p.free > 0 && p.held && p.under_cap
    }));
    out
}

#[cfg(test)]
mod tests;
