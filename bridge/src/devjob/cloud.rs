//! **DEV JOBS ON KC1** (`host: "cloud"`): the settings, the decisions and the burst workers.
//!
//! The design is `docs/devjob-cloud.md`. A cloud run is a [`super::DevJobs`] of its own, built
//! from `[devjob.cloud]` ([`CloudSettings::cluster_settings`]): the same Jobs, queue and reports
//! as the home cluster, in namespace `jesse-dev` on kc1, with these differences, each decided
//! here so it is tested without a cluster:
//!
//! - **Which drafts may go** ([`DraftHost`]): only one whose `devjob-host` is `cloud` or `any`.
//! - **When to merge** ([`merge_decision`]): asked for, and the repository on no
//!   [`DEFAULT_MERGE_DENY`] or `merge_deny` pattern. The Job does the merge, at green.
//! - **When a queued Job may start** ([`cloud_resumable`]): onto an idle, ready dev job burst
//!   worker only, because Kubernetes starts `activeDeadlineSeconds` on resume.
//! - **The workers** ([`plan_burst`], [`IdleClock`], [`Ledger`]): started on demand with
//!   `kc-burst up`, stopped once idle, extended while busy, under a hard daily cost cap.
//! - **What the agent is told** ([`cloud_paragraph`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::{Node, Pod};
use kube::api::{DeleteParams, ListParams, LogParams, Patch, PatchParams, PropagationPolicy};
use kube::Api;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{
    valid_label_value, ChainExtras, ChainInfo, ChainLink, CloudJobExtras, CloudKind, CloudStart,
    DevJobArgs, DevJobSettings, DevJobSlot, DevJobSpec, DevJobs, JobView, Started, StrandRef,
};

// ---- DEFAULTS ------------------------------------------------------------------------

/// The default `[devjob.cloud] model` (DJ72): what a Claude Job runs when its run names no model
/// of its own. Claude Code takes the alias `opus` as the newest Opus.
pub const DEFAULT_CLOUD_MODEL: &str = "opus";

/// The default `[devjob.cloud] namespace` on kc1.
pub const DEFAULT_NAMESPACE: &str = "jesse-dev";
/// The default `[devjob.cloud] kubeconfig`: the `jesse:devjob` ServiceAccount's token.
pub const DEFAULT_KUBECONFIG: &str = ".kube/kc1-devjob.yaml";
/// The default `[devjob.cloud] kc_burst_config`: kc-burst's own config, read once at boot for
/// its `max_ttl` ([`read_kc_burst_max_ttl`]). Home relative, expanded like [`DEFAULT_KUBECONFIG`].
pub const DEFAULT_KC_BURST_CONFIG: &str = ".config/kc-burst/config.toml";
/// The default `[devjob.cloud] max_concurrent`: the namespace quota's two pods.
pub const DEFAULT_MAX_CONCURRENT: usize = 2;
/// The cloud Job's `work` `emptyDir` `sizeLimit`: the run's checkout, cargo's target directory
/// and registry, npm's cache and whatever its tests write all live on it. 300Gi because a cloud
/// Job has its burst worker to itself (one job per worker, the required pod anti affinity in
/// [`super::build_cloud_job`]) and a worker has about 394 GB of local disk; at 60Gi the kubelet
/// evicted long Trovato runs on 2026-12-04 (exit 137, then 143 on the retry). It is only a cap
/// and reserves nothing: the 20Gi `ephemeral-storage` request is what the namespace quota counts.
pub const CLOUD_WORK_DISK: &str = "300Gi";
/// Where `kc-burst` is installed on the Studio.
pub const DEFAULT_KC_BURST: &str = "/usr/local/bin/kc-burst";
/// DigitalOcean's 4 vCPU, 16 GB general purpose worker: one dev job per worker, with room for
/// a Rust workspace the size of trovato to build and test ([`DEFAULT_JOB_MEMORY_GI`]).
pub const DEFAULT_BURST_SIZE: &str = "g-4vcpu-16gb";
/// A worker's first TTL. Extended while it is busy, at most [`MAX_WORKER_LIFE_MINUTES`].
pub const DEFAULT_BURST_TTL_MINUTES: u64 = 240;
/// The longest a worker lives, extensions included: the burst system's own hard ceiling,
/// kc-burst's `max_ttl` and the reaper's `--max-age`, both 24 hours once the DJ68 companion
/// change in `jeremyandrews/k3s` raises them from 12. Neither kc-burst nor DigitalOcean limits a
/// droplet's life; the ceiling is a setting, sized so no run is cut off while it works.
/// [`CloudSettings::problems`] refuses a configured `worker_life_minutes` above this;
/// [`CloudSettings::effective_worker_life_minutes`] caps it further, live, at whatever
/// kc-burst's own config actually says.
pub const MAX_WORKER_LIFE_MINUTES: u64 = 1440;
/// The default `[devjob.cloud] job_memory_gi`: the pod's memory limit, sized for a 16 GB worker
/// less what the node itself keeps.
pub const DEFAULT_JOB_MEMORY_GI: u32 = 14;
/// The default `[devjob.cloud] job_memory_request_gi`.
pub const DEFAULT_JOB_MEMORY_REQUEST_GI: u32 = 12;
/// The default `[devjob.cloud] job_cpu`: the pod's CPU limit. `CARGO_BUILD_JOBS` is the
/// agent's share of it ([`AgentResources::build_jobs`]).
pub const DEFAULT_JOB_CPU: u32 = 4;
/// The default `[devjob.cloud] job_cpu_request`.
pub const DEFAULT_JOB_CPU_REQUEST: u32 = 3;
/// The resources a Job gets on DigitalOcean's 8 GB, 4 vCPU workers when the config names one as
/// its `burst_size` and sets no resources of its own: what every cloud Job had before the
/// resources came from config, so a config pinned to that size still schedules.
pub const SMALL_WORKER_RESOURCES: JobResources = JobResources {
    memory_gi: 7,
    memory_request_gi: 6,
    cpu: 4,
    cpu_request: 3,
};

/// A size slug's memory in GB and its vCPUs, read from its name (`g-4vcpu-16gb` is 16 and 4;
/// `s-4vcpu-8gb-intel` is 8 and 4). `None` for either part the name does not carry.
pub fn size_shape(slug: &str) -> (Option<u32>, Option<u32>) {
    let mut gb = None;
    let mut vcpu = None;
    for part in slug.split('-') {
        if let Some(n) = part.strip_suffix("gb").and_then(|n| n.parse().ok()) {
            gb = Some(n);
        } else if let Some(n) = part.strip_suffix("vcpu").and_then(|n| n.parse().ok()) {
            vcpu = Some(n);
        }
    }
    (gb, vcpu)
}

/// The Job's default resources for a worker size: [`SMALL_WORKER_RESOURCES`] on an 8 GB worker
/// or smaller, else the defaults sized for [`DEFAULT_BURST_SIZE`].
pub fn default_resources_for(slug: &str) -> JobResources {
    match size_shape(slug).0 {
        Some(gb) if gb < 16 => SMALL_WORKER_RESOURCES,
        _ => JobResources {
            memory_gi: DEFAULT_JOB_MEMORY_GI,
            memory_request_gi: DEFAULT_JOB_MEMORY_REQUEST_GI,
            cpu: DEFAULT_JOB_CPU,
            cpu_request: DEFAULT_JOB_CPU_REQUEST,
        },
    }
}

// ---- THE SERVICES BESIDE THE AGENT ---------------------------------------------------

/// A service sidecar's fixed requests and limits. Taken out of the agent's share, so the pod's
/// total stays exactly what `[devjob.cloud]` configures and the namespace quota needs no edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidecarResources {
    pub memory_request_mi: u64,
    pub memory_limit_mi: u64,
    /// Request and limit alike.
    pub cpu_milli: u64,
}

/// `postgres:16`: trovato's integration tests on a small database.
pub const POSTGRES_SIDECAR: SidecarResources = SidecarResources {
    memory_request_mi: 512,
    memory_limit_mi: 1024,
    cpu_milli: 500,
};
/// `redis:7`, with no persistence.
pub const REDIS_SIDECAR: SidecarResources = SidecarResources {
    memory_request_mi: 128,
    memory_limit_mi: 256,
    cpu_milli: 250,
};
/// The sidecars' images, pinned by tag: the versions trovato's CI runs.
pub const POSTGRES_IMAGE: &str = "postgres:16";
pub const REDIS_IMAGE: &str = "redis:7";
/// The uid and gid both images run their server as (`postgres` and `redis`, 999 in each).
pub const SERVICE_UID: u64 = 999;
/// The agent's environment, exactly as trovato's CI sets it.
pub const DATABASE_URL: &str = "postgres://trovato:trovato@localhost:5432/trovato_test";
pub const REDIS_URL: &str = "redis://127.0.0.1:6379";
/// The least the agent may keep once the sidecars have theirs: below this the bridge refuses
/// to boot rather than start runs that cannot build.
pub const AGENT_MIN_MEMORY_MI: u64 = 2048;
pub const AGENT_MIN_CPU_MILLI: u64 = 1000;

/// The agent container's own requests and limits, in MiB and millicores. `u64`, so every
/// `u32` the config accepts converts exactly: `u32::MAX` GiB is a valid, if absurd, limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentResources {
    pub memory_request_mi: u64,
    pub memory_limit_mi: u64,
    pub cpu_request_milli: u64,
    pub cpu_limit_milli: u64,
}

impl AgentResources {
    /// `CARGO_BUILD_JOBS`: the agent's CPU limit, rounded down, at least 1.
    pub fn build_jobs(&self) -> u64 {
        (self.cpu_limit_milli / 1000).max(1)
    }
}

/// A memory quantity as Kubernetes reads it: whole GiB as `NGi`, else `NMi`.
pub fn memory_quantity(mi: u64) -> String {
    if mi.is_multiple_of(1024) {
        format!("{}Gi", mi / 1024)
    } else {
        format!("{mi}Mi")
    }
}

/// A CPU quantity: whole CPUs as `N`, else `Nm`.
pub fn cpu_quantity(milli: u64) -> String {
    if milli.is_multiple_of(1000) {
        (milli / 1000).to_string()
    } else {
        format!("{milli}m")
    }
}

impl JobResources {
    /// What the agent container keeps: the pod's configured totals, less the sidecars' when
    /// `services` is on. Saturates at zero; [`CloudSettings::resource_problems`] refuses a size
    /// that would get there.
    pub fn agent(&self, services: bool) -> AgentResources {
        let (mem_req, mem_lim, cpu) = if services {
            let s = [POSTGRES_SIDECAR, REDIS_SIDECAR];
            (
                s.iter().map(|x| x.memory_request_mi).sum(),
                s.iter().map(|x| x.memory_limit_mi).sum(),
                s.iter().map(|x| x.cpu_milli).sum(),
            )
        } else {
            (0, 0, 0)
        };
        AgentResources {
            memory_request_mi: (u64::from(self.memory_request_gi) * 1024).saturating_sub(mem_req),
            memory_limit_mi: (u64::from(self.memory_gi) * 1024).saturating_sub(mem_lim),
            cpu_request_milli: (u64::from(self.cpu_request) * 1000).saturating_sub(cpu),
            cpu_limit_milli: (u64::from(self.cpu) * 1000).saturating_sub(cpu),
        }
    }
}

/// A worker with no dev job pod for this long is stopped, unless a queued run wants it.
pub const DEFAULT_IDLE_MINUTES: u64 = 10;
/// The default `[devjob.cloud] agent_idle_minutes`: how long the entrypoint lets a run go with
/// no output, no new checkpoint and an idle process tree before it ends it as failed.
pub const DEFAULT_AGENT_IDLE_MINUTES: u64 = 45;
/// The most `agent_idle_minutes` may be, in `[devjob]` and `[devjob.cloud]` alike: a day, longer
/// than any run's agent time, so the watchdog is never longer than the run it watches and its
/// `IDLE_WATCHDOG_SECONDS` always fits the entrypoint's shell arithmetic.
pub const MAX_AGENT_IDLE_MINUTES: u64 = 1440;
/// The hard daily cap on what the workers this bridge starts may cost.
pub const DEFAULT_DAILY_COST_CAP_EUR: f64 = 5.0;
/// `s-4vcpu-8gb-intel` in fra1: $0.08333 an hour on 2026-10-28, at kc-burst's 0.92. Not yet
/// re-read for [`DEFAULT_BURST_SIZE`] (`g-4vcpu-16gb` costs more): set `hourly_cost_eur` from
/// `doctl compute size list -o json` so the daily cap counts the bigger worker's price.
pub const DEFAULT_HOURLY_COST_EUR: f64 = 0.0767;
/// The ledger of committed cost, under the bridge's state directory.
pub const DEFAULT_LEDGER: &str = ".jesse-bridge/devjob-cloud-ledger.json";
/// Repositories that never merge automatically, whatever the config says.
pub const DEFAULT_MERGE_DENY: [&str; 2] = ["tag1consulting/scolta*", "tag1consulting/goose"];
/// How long the entrypoint waits for CI on one head before it gives up merging.
pub const MERGE_WAIT_SECONDS: u64 = 2400;
/// The entrypoint's rebase-and-wait attempts before a merge.
pub const MERGE_ATTEMPTS: u64 = 3;
/// The merge path's full wait, in minutes: [`MERGE_WAIT_SECONDS`] times [`MERGE_ATTEMPTS`].
pub const MERGE_WAITS_MINUTES: u64 = MERGE_WAIT_SECONDS * MERGE_ATTEMPTS / 60;
/// What the entrypoint needs after the agent exits (rebase onto `origin/main`, the test
/// command, push, open the pull request) before the merge wait even starts. Not sized from the
/// entrypoint's own code: it lives in `cloud/infrastructure/jesse-dev/` in `jeremyandrews/k3s`,
/// a separate repository this worker has no access to; 30 minutes is a conservative estimate for
/// that handful of steps on a 3 CPU worker.
pub const FINISH_ALLOWANCE_SECS: u64 = 30 * 60;
/// The default `[devjob.cloud] max_timeout_minutes`: the largest `timeout_minutes` a cloud
/// start may be granted. Sized so the Job's own deadline ([`cloud_deadline_secs`]) plus
/// [`BOOT_ALLOWANCE_MINUTES`] exactly fits [`DEFAULT_WORKER_LIFE_MINUTES`]: 1440 - 15 - 120 - 30.
pub const DEFAULT_MAX_TIMEOUT_MINUTES: u64 = DEFAULT_WORKER_LIFE_MINUTES
    - BOOT_ALLOWANCE_MINUTES
    - MERGE_WAITS_MINUTES
    - FINISH_ALLOWANCE_SECS / 60;
/// The default `[devjob.cloud] worker_life_minutes`, and [`MAX_WORKER_LIFE_MINUTES`]: a kc1
/// burst worker may live a full 24 hours once the burst system's own limits are raised to match
/// (the DJ68 companion change in `jeremyandrews/k3s`). [`CloudSettings::problems`] refuses more;
/// a shorter live `max_ttl` (12 hours until kc-burst's config on the Studio is raised) is
/// enforced instead by [`CloudSettings::effective_worker_life_minutes`].
pub const DEFAULT_WORKER_LIFE_MINUTES: u64 = MAX_WORKER_LIFE_MINUTES;
/// Time from `kc-burst up` to a worker being ready and idle, before any Job can resume onto it
/// and start its own `activeDeadlineSeconds` clock. [`CloudSettings::problems`]'s margin.
pub const BOOT_ALLOWANCE_MINUTES: u64 = 15;
/// The pod's `terminationGracePeriodSeconds`: the entrypoint's time, between the deadline's
/// SIGTERM and the SIGKILL, to push its SIGTERM checkpoint to `jesse/<slug>-wip` and print its
/// report. Kubernetes' own default (30s) is not enough; the k3s Job template uses this value.
pub const CHECKPOINT_GRACE_SECS: u64 = 120;
/// The default `[devjob.cloud] max_continuations`: how many times a capped run may be continued
/// as `<run_id>-c2`, `-c3`, and so on before the chain stops on its own. `0` turns continuations off.
pub const DEFAULT_MAX_CONTINUATIONS: u32 = 3;
/// The most `max_continuations` may be set to ([`CloudSettings::problems`]).
pub const MAX_MAX_CONTINUATIONS: u32 = 10;

/// The node label `kc-burst up --label` puts on a dev job worker; the admission policy in
/// `jesse-dev` requires pods to select it.
pub const POOL_LABEL: &str = "kc.pozza/pool";
pub const POOL_VALUE: &str = "devjob";
/// The labels kc-burst puts on every worker.
pub const BURST_LABEL: &str = "kc.pozza/burst";
pub const RUN_LABEL: &str = "kc.pozza/run";
/// A busy worker this close to its expiry is extended by [`EXTEND_BY`].
pub const EXTEND_WITHIN: Duration = Duration::from_secs(30 * 60);
pub const EXTEND_BY: Duration = Duration::from_secs(60 * 60);
/// What [`extension_secs`] adds for the lag of a pass, of `kc-burst status` and of the Job
/// controller behind the time they report.
pub const EXTEND_MARGIN: Duration = Duration::from_secs(5 * 60);
/// After a refused `kc-burst up`, the next is tried this much later.
pub const UP_RETRY: Duration = Duration::from_secs(5 * 60);

/// On a cloud Job: the run id its report is named by.
pub const LABEL_RUN_ID: &str = "jesse.dev/run-id";
/// On a cloud Job: what was decided about merging (`true`, `false`, or `denied: <pattern>`).
pub const ANN_MERGE: &str = "jesse.dev/merge";
/// On a reviewed run's cloud Job: `hold`, `continue-hold` or `answer`, its `REVIEW`
/// ([`ReviewMode`]).
pub const ANN_REVIEW: &str = "jesse.dev/review";
/// On a cloud Job a person cancelled.
pub const ANN_CANCELLED: &str = "jesse.dev/cancelled";
/// On a cloud Job the bridge ended because the worker it was pinned to is gone: that worker's
/// node name ([`lost_worker_jobs`]).
pub const ANN_LOST_WORKER: &str = "jesse.dev/lost-worker";
/// How long a released Job's pinned worker must stay missing from the node list before the
/// bridge ends the Job, so one odd listing cannot end a run.
pub const LOST_WORKER_GRACE: Duration = Duration::from_secs(3 * 60);
/// The draft key that asks a cloud run to merge at green.
pub const MERGE_KEY: &str = "devjob-merge";
/// Where the agent may write the pull request's title, inside the Job.
pub const PR_TITLE_FILE: &str = "/home/agent/work/pr-title.txt";
/// Where the agent writes its report, inside the Job.
pub const RUN_REPORT_FILE: &str = "/home/agent/work/report.md";
/// On a continuation Job only: the chain's first run's id. Absent on link 0 ([`ChainInfo::of`]).
pub const ANN_CHAIN_ROOT: &str = "jesse.dev/chain-root";
/// On a continuation Job only: its own link number (link 0 is the first run).
pub const ANN_CONTINUATION: &str = "jesse.dev/continuation";
/// On a continuation Job only: the previous link's run id.
pub const ANN_CONTINUATION_OF: &str = "jesse.dev/continuation-of";
/// On a continuation Job only: every earlier link, as JSON ([`ChainLink`]).
pub const ANN_CHAIN: &str = "jesse.dev/chain";
/// On a finished cloud Job that continued: the new run's id.
pub const ANN_CONTINUED_AS: &str = "jesse.dev/continued-as";

// ---- SETTINGS ------------------------------------------------------------------------

/// Whether `s` is a Kubernetes Secret name: a DNS subdomain (RFC 1123), lowercase letters,
/// digits, `-` and `.`, at most 253 characters, each `.` separated label non-empty and starting
/// and ending with a letter or digit.
pub fn valid_secret_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|label| {
            let b = label.as_bytes();
            !b.is_empty()
                && b.iter()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
                && b[0] != b'-'
                && b[b.len() - 1] != b'-'
        })
}

/// `[devjob.cloud]` in the bridge TOML.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudToml {
    #[serde(default)]
    pub enabled: bool,
    pub kubeconfig: Option<PathBuf>,
    pub namespace: Option<String>,
    /// Ignored since DJ61 ([`channel::IMAGE_IGNORED_WARNING`]): it still parses, so a config
    /// that names it keeps booting, but the image channel chooses the image.
    pub image: Option<String>,
    /// Freeze this pool on one image (`<repository>@sha256:<64 hex>`): the channel never
    /// changes it.
    pub image_pin: Option<String>,
    /// Where the channel's images are pulled from.
    pub image_repository: Option<String>,
    /// The repository whose workflow builds the images, and where a repair run goes.
    pub image_source_repo: Option<String>,
    /// The workflow file whose successful runs on `main` are the builds.
    pub image_workflow: Option<String>,
    /// How often the channel looks for a newer build.
    pub image_poll_minutes: Option<u64>,
    /// `false`: the channel never polls or smoke tests; pools without a pin stay on its
    /// `current`.
    pub image_auto: Option<bool>,
    pub max_concurrent: Option<usize>,
    pub kc_burst: Option<PathBuf>,
    pub burst_size: Option<String>,
    pub burst_ttl_minutes: Option<u64>,
    pub idle_minutes: Option<u64>,
    /// The entrypoint's idle watchdog, in minutes; 0 turns it off.
    pub agent_idle_minutes: Option<u64>,
    pub daily_cost_cap_eur: Option<f64>,
    pub hourly_cost_eur: Option<f64>,
    pub job_memory_gi: Option<u32>,
    pub job_memory_request_gi: Option<u32>,
    pub job_cpu: Option<u32>,
    pub job_cpu_request: Option<u32>,
    /// Postgres 16 and Redis 7 beside the agent; default on.
    pub services: Option<bool>,
    /// Added to [`DEFAULT_MERGE_DENY`], never replacing it.
    #[serde(default)]
    pub merge_deny: Vec<String>,
    pub ledger: Option<PathBuf>,
    /// The largest `timeout_minutes` a cloud start may be granted. Bridge 0.219.0 named this
    /// cap `max_agent_minutes`; a config that still says so keeps booting.
    #[serde(alias = "max_agent_minutes")]
    pub max_timeout_minutes: Option<u64>,
    /// How long a burst worker may live, kc-burst's own `max_ttl`.
    pub worker_life_minutes: Option<u64>,
    /// How many times a capped run may continue as `<run_id>-c2`, `-c3`, and so on. `0` turns
    /// continuations off.
    pub max_continuations: Option<u32>,
    /// Where kc-burst's own config lives, for its `max_ttl` ([`read_kc_burst_max_ttl`]).
    pub kc_burst_config: Option<PathBuf>,
    /// Who a cloud `any` run held only by Claude starts on (DJ45): the first available of
    /// these, `codex` and `kimi` in order. Absent is `[devjob] overflow_agents`; `[]` turns the
    /// cloud's overflow off.
    pub overflow_agents: Option<Vec<String>>,
    /// How long an overflow agent whose cloud credential failed is passed over, in minutes.
    /// Default 60.
    pub credential_retry_minutes: Option<u64>,
    /// The Kubernetes Secret, in [`Self::namespace`], the Job's agent reads its credentials
    /// from (DJ55): one Claude account per Secret. Default [`DEFAULT_SECRET`].
    pub secret: Option<String>,
    /// The model a Claude Job of this pool runs when its run names none of its own (DJ72), as
    /// the Job's `MODEL`. Default [`DEFAULT_CLOUD_MODEL`]; a pool table may set its own.
    pub model: Option<String>,
    /// Reserve this pool for the rounds that finish work on an open pull request (DJ74): a land
    /// round, or a reply or continuation of a run with an open pull request. A new run never
    /// takes its slots. Only a pool table may set it; never inherited from `[devjob.cloud]`.
    pub land_rounds_only: Option<bool>,
    /// `[devjob.cloud.pools.<name>]`, in config order (DJ55): each a partial table overlaid on
    /// this one ([`CloudPools::from_toml`]). Empty: the one pool `main`, which is this table.
    #[serde(default, deserialize_with = "pools::ordered_pools")]
    pub pools: Vec<(String, CloudToml)>,
}

/// A cloud Job's container resources, from [`CloudSettings`]: what [`super::build_cloud_job`]
/// writes, never literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobResources {
    pub memory_gi: u32,
    pub memory_request_gi: u32,
    pub cpu: u32,
    pub cpu_request: u32,
}

impl Default for JobResources {
    fn default() -> Self {
        CloudSettings::default().job_resources()
    }
}

/// `[devjob.cloud]`, resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudSettings {
    pub enabled: bool,
    pub kubeconfig: PathBuf,
    pub namespace: String,
    /// `image_pin`: this pool runs exactly this image. `None`: the image channel chooses.
    pub image_pin: Option<String>,
    /// The table still names `image`, which is ignored ([`channel::IMAGE_IGNORED_WARNING`]).
    pub image_ignored: bool,
    pub image_repository: String,
    pub image_source_repo: String,
    pub image_workflow: String,
    pub image_poll_minutes: u64,
    pub image_auto: bool,
    /// The channel's state file ([`channel::DEFAULT_CHANNEL_STATE`] under the home).
    pub image_state: PathBuf,
    pub max_concurrent: usize,
    pub kc_burst: PathBuf,
    pub burst_size: String,
    pub burst_ttl_minutes: u64,
    pub idle_minutes: u64,
    /// The entrypoint's idle watchdog ([`DEFAULT_AGENT_IDLE_MINUTES`]): a run whose agent or
    /// test command has printed nothing, pushed no new checkpoint and used almost no CPU in its
    /// whole process tree for this long is ended as failed, `idle N min`, with its process tree
    /// in the report. 0 turns it off.
    pub agent_idle_minutes: u64,
    pub daily_cost_cap_eur: f64,
    pub hourly_cost_eur: f64,
    /// The Job's memory limit and request, in GiB, and its CPU limit and request. Sized to
    /// [`Self::burst_size`]: the worker runs one dev job.
    pub job_memory_gi: u32,
    pub job_memory_request_gi: u32,
    pub job_cpu: u32,
    pub job_cpu_request: u32,
    /// Postgres 16 and Redis 7 run as sidecars in every cloud pod, their sizes taken out of the
    /// agent's ([`JobResources::agent`]). Off: the single container pod of 0.222.0.
    pub services: bool,
    /// [`DEFAULT_MERGE_DENY`] and then the config's own.
    pub merge_deny: Vec<String>,
    pub ledger: PathBuf,
    pub max_timeout_minutes: u64,
    pub worker_life_minutes: u64,
    pub max_continuations: u32,
    /// Where kc-burst's own config lives: its `max_ttl` is read from here, once, into
    /// [`Self::kc_burst_max_ttl_minutes`]. The bridge never opens it for anything else.
    pub kc_burst_config: PathBuf,
    /// kc-burst's own `max_ttl`, in minutes, read from [`Self::kc_burst_config`] once at boot
    /// ([`read_kc_burst_max_ttl`]). `None` until that read runs — so [`CloudSettings::default`]
    /// and every settings built straight from TOML carry the configured values alone — or when
    /// the file could not be read or parsed.
    pub kc_burst_max_ttl_minutes: Option<u64>,
    /// `overflow_agents`, as written; `None` follows `[devjob] overflow_agents`
    /// ([`CloudSettings::overflow`]).
    pub overflow_agents: Option<Vec<String>>,
    /// `credential_retry_minutes`, resolved.
    pub credential_retry_minutes: u64,
    /// `secret`, resolved: the Secret the pool's Jobs read their credentials from.
    pub secret: String,
    /// `model`, resolved (DJ72): the `MODEL` of every Claude Job of this pool whose run names
    /// no model of its own ([`cloud_job_model`]). Never empty on a config that boots.
    pub model: String,
    /// `land_rounds_only` (DJ74): the pool takes only rounds of runs with an open pull request
    /// ([`crate::hostrun::RunRecord::is_pull_round`]). False when the key is absent.
    pub land_rounds_only: bool,
    /// The pool these settings are (DJ55): [`MAIN_POOL`] for `[devjob.cloud]` itself.
    pub pool: String,
}

impl Default for CloudSettings {
    fn default() -> Self {
        CloudSettings::from_toml(None, "")
    }
}

fn expand(p: &Path, home: &str) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) if !home.is_empty() => Path::new(home).join(rest),
        _ => p.to_path_buf(),
    }
}

impl CloudSettings {
    pub fn from_toml(t: Option<CloudToml>, home: &str) -> CloudSettings {
        let t = t.unwrap_or_default();
        let mut merge_deny: Vec<String> =
            DEFAULT_MERGE_DENY.iter().map(|s| s.to_string()).collect();
        for p in t.merge_deny {
            let p = p.trim().to_string();
            if !p.is_empty() && !merge_deny.contains(&p) {
                merge_deny.push(p);
            }
        }
        let burst_size = t
            .burst_size
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| DEFAULT_BURST_SIZE.to_string());
        // Absent keys follow the worker: a config pinned to a smaller size keeps fitting it.
        let sized = default_resources_for(&burst_size);
        CloudSettings {
            enabled: t.enabled,
            kubeconfig: match t.kubeconfig {
                Some(p) => expand(&p, home),
                None => Path::new(home).join(DEFAULT_KUBECONFIG),
            },
            namespace: t
                .namespace
                .map(|n| n.trim().to_string())
                .unwrap_or_else(|| DEFAULT_NAMESPACE.to_string()),
            image_pin: t
                .image_pin
                .map(|i| i.trim().to_string())
                .filter(|i| !i.is_empty()),
            image_ignored: t.image.is_some(),
            image_repository: t
                .image_repository
                .map(|r| r.trim().to_string())
                .unwrap_or_else(|| channel::DEFAULT_IMAGE_REPOSITORY.to_string()),
            image_source_repo: t
                .image_source_repo
                .map(|r| r.trim().to_string())
                .unwrap_or_else(|| channel::DEFAULT_IMAGE_SOURCE_REPO.to_string()),
            image_workflow: t
                .image_workflow
                .map(|r| r.trim().to_string())
                .unwrap_or_else(|| channel::DEFAULT_IMAGE_WORKFLOW.to_string()),
            image_poll_minutes: t
                .image_poll_minutes
                .unwrap_or(channel::DEFAULT_IMAGE_POLL_MINUTES),
            image_auto: t.image_auto.unwrap_or(true),
            image_state: Path::new(home).join(channel::DEFAULT_CHANNEL_STATE),
            max_concurrent: t.max_concurrent.unwrap_or(DEFAULT_MAX_CONCURRENT),
            kc_burst: t
                .kc_burst
                .map(|p| expand(&p, home))
                .unwrap_or_else(|| PathBuf::from(DEFAULT_KC_BURST)),
            burst_size,
            burst_ttl_minutes: t.burst_ttl_minutes.unwrap_or(DEFAULT_BURST_TTL_MINUTES),
            idle_minutes: t.idle_minutes.unwrap_or(DEFAULT_IDLE_MINUTES),
            agent_idle_minutes: t.agent_idle_minutes.unwrap_or(DEFAULT_AGENT_IDLE_MINUTES),
            daily_cost_cap_eur: t.daily_cost_cap_eur.unwrap_or(DEFAULT_DAILY_COST_CAP_EUR),
            hourly_cost_eur: t.hourly_cost_eur.unwrap_or(DEFAULT_HOURLY_COST_EUR),
            job_memory_gi: t.job_memory_gi.unwrap_or(sized.memory_gi),
            job_memory_request_gi: t.job_memory_request_gi.unwrap_or(sized.memory_request_gi),
            job_cpu: t.job_cpu.unwrap_or(sized.cpu),
            job_cpu_request: t.job_cpu_request.unwrap_or(sized.cpu_request),
            services: t.services.unwrap_or(true),
            merge_deny,
            ledger: match t.ledger {
                Some(p) => expand(&p, home),
                None => Path::new(home).join(DEFAULT_LEDGER),
            },
            // With no cap named, the most the configured worker life fits, so a config that
            // names only `worker_life_minutes` (720 under 0.254.0) still boots and its runs get
            // what that life allows.
            max_timeout_minutes: t.max_timeout_minutes.unwrap_or_else(|| {
                max_timeout_for_life(t.worker_life_minutes.unwrap_or(DEFAULT_WORKER_LIFE_MINUTES))
            }),
            worker_life_minutes: t.worker_life_minutes.unwrap_or(DEFAULT_WORKER_LIFE_MINUTES),
            max_continuations: t.max_continuations.unwrap_or(DEFAULT_MAX_CONTINUATIONS),
            kc_burst_config: match t.kc_burst_config {
                Some(p) => expand(&p, home),
                None => Path::new(home).join(DEFAULT_KC_BURST_CONFIG),
            },
            kc_burst_max_ttl_minutes: None,
            overflow_agents: t.overflow_agents,
            credential_retry_minutes: t
                .credential_retry_minutes
                .unwrap_or(crate::hostrun::author::DEFAULT_CREDENTIAL_RETRY_MINUTES),
            secret: t
                .secret
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| DEFAULT_SECRET.to_string()),
            model: t
                .model
                .map(|m| m.trim().to_string())
                .unwrap_or_else(|| DEFAULT_CLOUD_MODEL.to_string()),
            land_rounds_only: t.land_rounds_only.unwrap_or(false),
            pool: MAIN_POOL.to_string(),
        }
    }

    /// The cloud's overflow agents, in order: its own `overflow_agents`, else the Studio's
    /// (`studio`, `[devjob] overflow_agents` as written). Empty when they do not parse, which
    /// [`CloudSettings::problems`] refuses to boot with.
    pub fn overflow(&self, studio: &[String]) -> Vec<crate::hostrun::author::Author> {
        let raw = self.overflow_agents.as_deref().unwrap_or(studio);
        crate::hostrun::author::parse_overflow_in("[devjob.cloud]", raw).unwrap_or_default()
    }

    /// Why `[devjob.cloud]` may not boot. Empty when it is off.
    pub fn problems(&self, devjob_enabled: bool) -> Vec<String> {
        let mut out = Vec::new();
        if !self.enabled {
            return out;
        }
        if !devjob_enabled {
            out.push(
                "[devjob.cloud] enabled needs [devjob] enabled: the cloud host is part of the \
                 devjob server"
                    .into(),
            );
        }
        if let Err(e) = super::read_kubeconfig(&self.kubeconfig) {
            out.push(format!(
                "[devjob.cloud] kubeconfig {} is unreadable: {e}",
                self.kubeconfig.display()
            ));
        }
        if let Some(pin) = &self.image_pin {
            if !super::is_digest_reference(pin) {
                out.push(format!(
                    "[devjob.cloud] image_pin {pin:?} is not pinned by digest \
                     (<repository>@sha256:<64 hex>); name the amd64 build's digest"
                ));
            }
        }
        if channel::split_repository(&self.image_repository).is_none()
            || self.image_repository.contains(['@', ':', ' '])
        {
            out.push(format!(
                "[devjob.cloud] image_repository {:?} is not <registry>/<path>",
                self.image_repository
            ));
        }
        if !super::valid_repo(&self.image_source_repo) {
            out.push(format!(
                "[devjob.cloud] image_source_repo {:?} is not owner/name",
                self.image_source_repo
            ));
        }
        if self.image_workflow.is_empty()
            || !self
                .image_workflow
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        {
            out.push(format!(
                "[devjob.cloud] image_workflow {:?} is not a workflow file name",
                self.image_workflow
            ));
        }
        if self.image_poll_minutes == 0 {
            out.push("[devjob.cloud] image_poll_minutes must be at least 1".into());
        }
        if self.namespace.is_empty() || !super::valid_slug(&self.namespace) {
            out.push(format!(
                "[devjob.cloud] namespace {:?} is not a namespace name",
                self.namespace
            ));
        }
        if self.max_concurrent == 0 {
            out.push("[devjob.cloud] max_concurrent must be at least 1".into());
        }
        if !valid_secret_name(&self.secret) {
            out.push(format!(
                "[devjob.cloud] secret {:?} is not a Secret name (lowercase a-z, 0-9, - and ., \
                 at most 253, each dot separated part starting and ending with a letter or digit)",
                self.secret
            ));
        }
        if self.model.is_empty() {
            out.push(
                "[devjob.cloud] model must name a model (opus, or a model id such as \
                 claude-opus-5-5), not be empty: a Claude Job with no model runs the account's \
                 default"
                    .into(),
            );
        } else if !super::valid_model(&self.model) {
            // The same bounds a start's own `model` is held to.
            out.push(format!(
                "[devjob.cloud] model {:?} is not a model id: at most 200 of a-z, A-Z, 0-9 and \
                 . _ - : / @",
                self.model
            ));
        }
        if let Some(raw) = &self.overflow_agents {
            if let Err(e) = crate::hostrun::author::parse_overflow_in("[devjob.cloud]", raw) {
                out.push(e);
            }
        }
        if self.credential_retry_minutes == 0 {
            out.push("[devjob.cloud] credential_retry_minutes must be at least 1".into());
        }
        if !self.kc_burst.is_file() {
            out.push(format!(
                "[devjob.cloud] kc_burst {} is not a file",
                self.kc_burst.display()
            ));
        }
        if self.burst_size.is_empty() || self.burst_size.contains(char::is_whitespace) {
            out.push(format!(
                "[devjob.cloud] burst_size {:?} is not a size",
                self.burst_size
            ));
        }
        if self.burst_ttl_minutes < 30 || self.burst_ttl_minutes > self.worker_life_minutes {
            out.push(format!(
                "[devjob.cloud] burst_ttl_minutes must be 30 to worker_life_minutes ({}), not {}",
                self.worker_life_minutes, self.burst_ttl_minutes
            ));
        }
        if self.idle_minutes == 0 {
            out.push("[devjob.cloud] idle_minutes must be at least 1".into());
        }
        if self.agent_idle_minutes > MAX_AGENT_IDLE_MINUTES {
            out.push(format!(
                "[devjob.cloud] agent_idle_minutes must be {MAX_AGENT_IDLE_MINUTES} or less (0 turns the watchdog off)"
            ));
        }
        if !(self.daily_cost_cap_eur.is_finite() && self.daily_cost_cap_eur > 0.0) {
            out.push("[devjob.cloud] daily_cost_cap_eur must be above 0".into());
        }
        if !(self.hourly_cost_eur.is_finite() && self.hourly_cost_eur > 0.0) {
            out.push("[devjob.cloud] hourly_cost_eur must be above 0".into());
        }
        out.extend(self.resource_problems());
        for p in &self.merge_deny {
            if !valid_deny_pattern(p) {
                out.push(format!(
                    "[devjob.cloud] merge_deny {p:?} is not owner/name or owner/prefix*"
                ));
            }
        }
        if self.max_timeout_minutes == 0 {
            out.push("[devjob.cloud] max_timeout_minutes must be at least 1".into());
        }
        if self.max_continuations > MAX_MAX_CONTINUATIONS {
            out.push(format!(
                "[devjob.cloud] max_continuations must be at most {MAX_MAX_CONTINUATIONS}"
            ));
        }
        if self.worker_life_minutes > MAX_WORKER_LIFE_MINUTES {
            out.push(format!(
                "[devjob.cloud] worker_life_minutes must be {MAX_WORKER_LIFE_MINUTES} or less: \
                 raise the burst system's own limits first (kc-burst's max_ttl and the \
                 reaper's --max-age)"
            ));
        }
        let min_worker_life =
            BOOT_ALLOWANCE_MINUTES + FINISH_ALLOWANCE_SECS / 60 + MERGE_WAITS_MINUTES + 1;
        if self.worker_life_minutes < min_worker_life {
            out.push(format!(
                "[devjob.cloud] worker_life_minutes must be at least {min_worker_life} \
                 minutes: a {BOOT_ALLOWANCE_MINUTES} minute boot allowance + the finish \
                 allowance ({}) + the merge waits ({MERGE_WAITS_MINUTES}) + 1 minute left for \
                 the agent",
                FINISH_ALLOWANCE_SECS / 60
            ));
        }
        let needed = self.max_timeout_minutes
            + FINISH_ALLOWANCE_SECS / 60
            + MERGE_WAITS_MINUTES
            + BOOT_ALLOWANCE_MINUTES;
        if needed > self.worker_life_minutes {
            out.push(format!(
                "[devjob.cloud] max_timeout_minutes ({}) + the finish allowance ({}) + the \
                 merge waits ({MERGE_WAITS_MINUTES}) + a {BOOT_ALLOWANCE_MINUTES} minute boot \
                 allowance = {needed} minutes, more than worker_life_minutes ({}); lower \
                 max_timeout_minutes or raise worker_life_minutes (to at most \
                 {MAX_WORKER_LIFE_MINUTES}, kc-burst's max_ttl)",
                self.max_timeout_minutes,
                FINISH_ALLOWANCE_SECS / 60,
                self.worker_life_minutes
            ));
        }
        out
    }

    /// Why the Job's resources or time cap are refused: each at least 1, each request at most
    /// its limit, a request the worker can hold, and with `services` on, at least
    /// [`AGENT_MIN_MEMORY_MI`] and [`AGENT_MIN_CPU_MILLI`] left to the agent.
    pub fn resource_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (key, v) in [
            ("job_memory_gi", self.job_memory_gi),
            ("job_memory_request_gi", self.job_memory_request_gi),
            ("job_cpu", self.job_cpu),
            ("job_cpu_request", self.job_cpu_request),
        ] {
            if v == 0 {
                out.push(format!("[devjob.cloud] {key} must be at least 1"));
            }
        }
        if self.job_memory_request_gi > self.job_memory_gi {
            out.push(format!(
                "[devjob.cloud] job_memory_request_gi {} is above job_memory_gi {}",
                self.job_memory_request_gi, self.job_memory_gi
            ));
        }
        if self.job_cpu_request > self.job_cpu {
            out.push(format!(
                "[devjob.cloud] job_cpu_request {} is above job_cpu {}",
                self.job_cpu_request, self.job_cpu
            ));
        }
        if self.services {
            let a = self.job_resources().agent(true);
            if a.memory_request_mi < AGENT_MIN_MEMORY_MI || a.memory_limit_mi < AGENT_MIN_MEMORY_MI
            {
                out.push(format!(
                    "[devjob.cloud] job_memory_request_gi {} / job_memory_gi {} leave the agent \
                     {} / {} once Postgres and Redis have theirs, less than {}; raise them or \
                     set services = false",
                    self.job_memory_request_gi,
                    self.job_memory_gi,
                    memory_quantity(a.memory_request_mi),
                    memory_quantity(a.memory_limit_mi),
                    memory_quantity(AGENT_MIN_MEMORY_MI),
                ));
            }
            if a.cpu_request_milli < AGENT_MIN_CPU_MILLI || a.cpu_limit_milli < AGENT_MIN_CPU_MILLI
            {
                out.push(format!(
                    "[devjob.cloud] job_cpu_request {} / job_cpu {} leave the agent {} / {} CPU \
                     once Postgres and Redis have theirs, less than {}; raise them or set \
                     services = false",
                    self.job_cpu_request,
                    self.job_cpu,
                    cpu_quantity(a.cpu_request_milli),
                    cpu_quantity(a.cpu_limit_milli),
                    cpu_quantity(AGENT_MIN_CPU_MILLI),
                ));
            }
            // The sidecars' memory requests sit below their limits, so the agent's request can
            // pass its limit when the configured request equals the configured limit.
            if a.memory_request_mi > a.memory_limit_mi {
                out.push(format!(
                    "[devjob.cloud] job_memory_request_gi {} must be below job_memory_gi {} \
                     with services on: the agent would request {} under a {} limit",
                    self.job_memory_request_gi,
                    self.job_memory_gi,
                    memory_quantity(a.memory_request_mi),
                    memory_quantity(a.memory_limit_mi),
                ));
            }
        }
        // A request the worker cannot hold leaves every Job pending: the node keeps some of
        // its memory, so the request must be below the worker's own.
        let (gb, vcpu) = size_shape(&self.burst_size);
        if let Some(gb) = gb {
            if self.job_memory_request_gi >= gb {
                out.push(format!(
                    "[devjob.cloud] job_memory_request_gi {} does not fit burst_size {:?} ({gb} GB)",
                    self.job_memory_request_gi, self.burst_size
                ));
            }
        }
        if let Some(vcpu) = vcpu {
            if self.job_cpu_request > vcpu {
                out.push(format!(
                    "[devjob.cloud] job_cpu_request {} does not fit burst_size {:?} ({vcpu} vCPU)",
                    self.job_cpu_request, self.burst_size
                ));
            }
        }
        out
    }

    /// [`Self::worker_life_minutes`], capped at kc-burst's own `max_ttl`
    /// ([`Self::kc_burst_max_ttl_minutes`]) when that was read: the bridge never promises a
    /// worker more life than the burst system itself will actually give it.
    pub fn effective_worker_life_minutes(&self) -> u64 {
        match self.kc_burst_max_ttl_minutes {
            Some(max_ttl) => self.worker_life_minutes.min(max_ttl),
            None => self.worker_life_minutes,
        }
    }

    /// [`Self::max_timeout_minutes`], capped at what [`Self::effective_worker_life_minutes`]
    /// leaves once the boot allowance, the finish allowance and the merge waits are taken out
    /// (saturating, at least 1 minute) — the same fit [`Self::problems`] checks at boot, applied
    /// live against whatever kc-burst's own `max_ttl` actually allows.
    pub fn effective_max_timeout_minutes(&self) -> u64 {
        let ceiling = self
            .effective_worker_life_minutes()
            .saturating_sub(BOOT_ALLOWANCE_MINUTES)
            .saturating_sub(MERGE_WAITS_MINUTES)
            .saturating_sub(FINISH_ALLOWANCE_SECS / 60)
            .max(1);
        self.max_timeout_minutes.min(ceiling)
    }

    /// One log line, when kc-burst's own `max_ttl` pulls either effective value below what is
    /// configured: for example, when the live config still says 8 hours while
    /// `worker_life_minutes` has been raised to [`DEFAULT_WORKER_LIFE_MINUTES`]. Meant to run
    /// once, at boot, after [`Self::kc_burst_max_ttl_minutes`] has been read.
    pub fn log_effective_caps(&self) {
        let life = self.effective_worker_life_minutes();
        let timeout = self.effective_max_timeout_minutes();
        if life < self.worker_life_minutes || timeout < self.max_timeout_minutes {
            eprintln!(
                "jesse-bridge: devjob cloud: kc-burst max_ttl is {} min (from {}), below \
                 worker_life_minutes {}: workers live {} min and agents get at most {} min",
                self.kc_burst_max_ttl_minutes.unwrap_or_default(),
                self.kc_burst_config.display(),
                self.worker_life_minutes,
                life,
                timeout,
            );
        }
    }

    /// The Job's resources.
    pub fn job_resources(&self) -> JobResources {
        JobResources {
            memory_gi: self.job_memory_gi,
            memory_request_gi: self.job_memory_request_gi,
            cpu: self.job_cpu,
            cpu_request: self.job_cpu_request,
        }
    }

    /// The `[devjob]` settings the cloud's own [`super::DevJobs`] runs with: kc1's kubeconfig,
    /// namespace, image and cap, the home table's default agent.
    pub fn cluster_settings(&self, home: &DevJobSettings) -> DevJobSettings {
        DevJobSettings {
            enabled: self.enabled,
            kubeconfig: self.kubeconfig.clone(),
            namespace: self.namespace.clone(),
            // The image channel chooses each Job's image ([`CloudRuntime::image_for`]); a pin
            // is this pool's fixed choice.
            image: self.image_pin.clone().unwrap_or_default(),
            max_concurrent: self.max_concurrent,
            default_agent: home.default_agent.clone(),
            agent_idle_minutes: self.agent_idle_minutes,
            service: DevJobSlot::default(),
            cloud: CloudSettings::default(),
            cloud_pools: CloudPools::default(),
            pace: home.pace,
            overflow_agents: home.overflow_agents.clone(),
            workflow_repos: home.workflow_repos.clone(),
            land_round_agent_minutes: home.land_round_agent_minutes,
            main_red_hold: home.main_red_hold,
            main_red_repos: home.main_red_repos.clone(),
            main_red_merge: home.main_red_merge,
            main_red_ci_pause: home.main_red_ci_pause,
            merge_base_every_hours: home.merge_base_every_hours,
        }
    }

    /// What one `up` commits against the day: its whole TTL.
    pub fn up_cost(&self) -> f64 {
        self.hourly_cost_eur * self.burst_ttl_minutes as f64 / 60.0
    }

    /// The longest `activeDeadlineSeconds` a cloud run can be given: [`cloud_deadline_secs`] at
    /// [`Self::effective_max_timeout_minutes`].
    pub fn max_deadline_secs(&self) -> u64 {
        self.effective_max_timeout_minutes() * 60
            + FINISH_ALLOWANCE_SECS
            + MERGE_WAIT_SECONDS * MERGE_ATTEMPTS
    }

    /// `MERGE_DENY` for the Job: the patterns, space separated.
    pub fn merge_deny_env(&self) -> String {
        self.merge_deny.join(" ")
    }
}

/// The longest `max_timeout_minutes` a worker that lives `worker_life_minutes` fits: that life
/// less the boot allowance, the finish allowance and the merge waits, at least 1 minute.
pub fn max_timeout_for_life(worker_life_minutes: u64) -> u64 {
    worker_life_minutes
        .saturating_sub(BOOT_ALLOWANCE_MINUTES)
        .saturating_sub(MERGE_WAITS_MINUTES)
        .saturating_sub(FINISH_ALLOWANCE_SECS / 60)
        .max(1)
}

/// The cloud Job's `activeDeadlineSeconds`, and what `build_cloud_job` also tells the entrypoint
/// as `JOB_DEADLINE_SECONDS` so it never starts a wait Kubernetes cannot let finish: the agent's
/// own timeout, [`FINISH_ALLOWANCE_SECS`] for what the entrypoint does after the agent exits
/// (rebase onto `origin/main`, the test command, push, open the pull request), and the merge
/// path's full wait. Unlike the home cluster's [`DevJobSpec::active_deadline_secs`] (twice the
/// timeout, so Kubernetes never kills the pod before the entrypoint prints its report), a cloud
/// worker cannot live past [`CloudSettings::effective_worker_life_minutes`], so doubling the
/// timeout would already not fit one.
pub fn cloud_deadline_secs(spec: &DevJobSpec) -> u64 {
    spec.agent_timeout_secs() + FINISH_ALLOWANCE_SECS + MERGE_WAIT_SECONDS * MERGE_ATTEMPTS
}

/// A cloud start's granted `timeout_minutes`: the request, capped at `max_timeout_minutes`
/// (this host's own cap, not [`super::MAX_TIMEOUT_MINUTES`]), or that cap itself when none was
/// asked. Since DJ67 a cloud run (or draft) that names no timeout gets the cloud's whole
/// effective maximum ([`CloudSettings::effective_max_timeout_minutes`]), not the cluster's
/// [`super::DEFAULT_TIMEOUT_MINUTES`], which a long prompt routinely overran.
pub fn cloud_capped_timeout_minutes(requested: Option<u64>, max_timeout_minutes: u64) -> u64 {
    requested
        .unwrap_or(max_timeout_minutes)
        .min(max_timeout_minutes)
}

/// The top level `max_ttl` string `[devjob.cloud] kc_burst_config` carries, when it has one.
#[derive(Debug, Clone, Default, Deserialize)]
struct KcBurstToml {
    max_ttl: Option<String>,
}

/// kc-burst's own `max_ttl`, in whole minutes rounded down, from its TOML config at `path` (the
/// same file kc-burst itself reads, at `~/.config/kc-burst/config.toml` by default; parsed with
/// the `humantime` crate kc-burst uses, so `"8h"`, `"12h"`, `"720m"` and `"11h 30m"` all read).
/// `None` when the file is missing, unreadable, not TOML, has no top level `max_ttl`, or that
/// value does not parse as a duration; each case logs one line naming the path and the reason,
/// never the file's contents — the file also names credential files.
pub fn read_kc_burst_max_ttl(path: &Path) -> Option<u64> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "jesse-bridge: devjob cloud: kc_burst_config {} is unreadable: {e}",
                path.display()
            );
            return None;
        }
    };
    let parsed: KcBurstToml = match toml::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            eprintln!(
                "jesse-bridge: devjob cloud: kc_burst_config {} is not valid TOML",
                path.display()
            );
            return None;
        }
    };
    let Some(max_ttl) = parsed.max_ttl else {
        eprintln!(
            "jesse-bridge: devjob cloud: kc_burst_config {} has no top level max_ttl",
            path.display()
        );
        return None;
    };
    match humantime::parse_duration(&max_ttl) {
        Ok(d) => Some(d.as_secs() / 60),
        Err(_) => {
            eprintln!(
                "jesse-bridge: devjob cloud: kc_burst_config {}: max_ttl does not parse as a \
                 duration",
                path.display()
            );
            None
        }
    }
}

// ---- ROUTING ---------------------------------------------------------------------------

/// What a draft's `devjob-host` says about where it may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftHost {
    /// No key: the Studio only, as before the cloud existed.
    Unset,
    Studio,
    Cloud,
    /// Whichever of a Studio slot and a cloud slot frees first.
    Any,
    /// A value none of the above: treated as Studio only.
    Other,
}

impl DraftHost {
    pub fn of(src: &str) -> DraftHost {
        match crate::strandjobs::fm(src, crate::hostrun::HOST_KEY).as_deref() {
            None => DraftHost::Unset,
            Some("studio") => DraftHost::Studio,
            Some("cloud") => DraftHost::Cloud,
            Some("any") => DraftHost::Any,
            Some(_) => DraftHost::Other,
        }
    }

    /// Whether a cloud start of the draft is allowed.
    pub fn cloud_capable(self) -> bool {
        matches!(self, DraftHost::Cloud | DraftHost::Any)
    }

    /// Whether a queued Studio run of the draft may be taken by a free cloud slot.
    pub fn drains_to_cloud(self) -> bool {
        self == DraftHost::Any
    }
}

/// Why a draft may not go to the cloud, or `Ok`.
pub fn check_cloud_capable(path: &str, src: &str) -> Result<(), String> {
    if DraftHost::of(src).cloud_capable() {
        Ok(())
    } else {
        Err(format!(
            "{path} does not say {}: cloud or any; only a draft that says it can run without the \
             Studio goes to the cloud",
            crate::hostrun::HOST_KEY
        ))
    }
}

/// A draft's `devjob-merge`, as a yes or no. Anything but `true` is no.
pub fn draft_merge(src: &str) -> bool {
    crate::strandjobs::fm(src, MERGE_KEY).as_deref() == Some("true")
}

// ---- MERGING -----------------------------------------------------------------------------

/// Whether `p` is `owner/name` or `owner/prefix*`.
pub fn valid_deny_pattern(p: &str) -> bool {
    let body = p.strip_suffix('*').unwrap_or(p);
    match body.split_once('/') {
        Some((owner, name)) => {
            !owner.is_empty()
                && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && (!name.is_empty() || p.ends_with('*'))
        }
        None => false,
    }
}

/// The first deny pattern `repo` matches: exact, or a prefix before a trailing `*`. Compared
/// without case, as GitHub names are.
pub fn denied_by<'a>(repo: &str, deny: &'a [String]) -> Option<&'a str> {
    let repo = repo.to_ascii_lowercase();
    deny.iter().map(String::as_str).find(|p| {
        let p = p.to_ascii_lowercase();
        match p.strip_suffix('*') {
            Some(prefix) => repo.starts_with(prefix),
            None => repo == p,
        }
    })
}

/// What a cloud run does about merging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeDecision {
    /// Asked for and allowed: the Job merges at green (`AUTO_MERGE=true`).
    AtGreen,
    /// Not asked for: the pull request is left open.
    No,
    /// Asked for, and the repository is on the deny list: left open.
    Denied(String),
}

impl MergeDecision {
    /// `AUTO_MERGE` for the Job.
    pub fn auto_merge_env(&self) -> &'static str {
        match self {
            MergeDecision::AtGreen => "true",
            _ => "",
        }
    }

    /// The Job's [`ANN_MERGE`].
    pub fn annotation(&self) -> String {
        match self {
            MergeDecision::AtGreen => "true".into(),
            MergeDecision::No => "false".into(),
            MergeDecision::Denied(p) => format!("denied: {p}"),
        }
    }

    /// [`MergeDecision::annotation`], read back: a continuation copies the finished Job's own
    /// decision rather than deciding again (the deny list, or what was asked, might have since
    /// changed). An annotation this does not recognise is `No`, same as one never asked for.
    pub fn from_annotation(s: &str) -> MergeDecision {
        match s {
            "true" => MergeDecision::AtGreen,
            s if s.starts_with("denied: ") => {
                MergeDecision::Denied(s["denied: ".len()..].to_string())
            }
            _ => MergeDecision::No,
        }
    }
}

/// The merge decision: `asked` (the tool's `merge`, else the draft's `devjob-merge`) and the deny
/// list. A repository on the list never merges, however it was asked.
pub fn merge_decision(repo: &str, asked: bool, deny: &[String]) -> MergeDecision {
    if !asked {
        return MergeDecision::No;
    }
    match denied_by(repo, deny) {
        Some(p) => MergeDecision::Denied(p.to_string()),
        None => MergeDecision::AtGreen,
    }
}

// ---- CONTINUATIONS ---------------------------------------------------------------------

/// Whether a capped run's continuation is made new, or one already exists to reuse: a crash or
/// a retried [`super::DevJobs::reconcile`] pass between creating the Job and annotating the
/// finished one as reported must not create two Jobs for one continuation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuationCreate {
    Create,
    Reuse,
}

/// [`ContinuationCreate`]: whether `new_run_id` is already the run id of a live or finished Job.
pub fn continuation_create_or_reuse(
    existing_run_ids: &[String],
    new_run_id: &str,
) -> ContinuationCreate {
    if existing_run_ids.iter().any(|id| id == new_run_id) {
        ContinuationCreate::Reuse
    } else {
        ContinuationCreate::Create
    }
}

/// What a capped run's finalize decides about continuing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuationDecision {
    /// Make (or reuse) the next link, numbered `link`.
    Continue { link: u32 },
    /// Make (or reuse) the next link, numbered `link`, on the branch and pull request the
    /// report already names (DJ67): the same Job a reply to the run would make, carrying the
    /// continuation prompt.
    ContinueOnPullRequest { link: u32 },
    /// Do not continue, and why.
    Stop(String),
    /// Do not continue a run whose report names a pull request, and why (DJ67): the chain
    /// cannot go on by itself, so the run ends `needs_you` and a reply continues it.
    StopForReply(String),
}

/// The rules, first match wins (`docs/devjob-cloud.md` and the DJ29 prompt's step 6):
///
/// 1. `cancelled`: a person cancelled the run.
/// 2. `oom_killed`: the pod was killed for memory.
/// 3. `!stopped_at_limit`: the run did not fail by hitting its time limit (a missing report, a
///    test failure, an unexplained `BackoffLimitExceeded`, out of memory already covered above).
/// 4. `needs_you`: the agent's final message began `NEEDS YOU`.
/// 5. `checkpoint`: `Err(reason)` when the checkpoint could not be read, or none was found, or
///    the one found does not look like the entrypoint's own.
/// 6. `current_link >= max_continuations`: this link is already at the cap (the first run is
///    link 0).
/// 7. `previous`: `Some((run id, tree))` the checkpoint resumed from; stop when its tree equals
///    the checkpoint just read (no progress was made).
///
/// Otherwise, continue as the next link (`current_link + 1`).
///
/// `has_pull_request` (the report already names a pull request) is no stop of its own since
/// DJ67. A run that pushed its branch and opened its pull request before its time limit is
/// continued on that branch and pull request ([`ContinuationDecision::ContinueOnPullRequest`]),
/// as a reply to it would continue it: its Job continues the pushed branch rather than starting
/// a new one, which the entrypoint refuses while `jesse/<slug>` exists. When rules 5 to 7 stop
/// such a run, the stop is [`ContinuationDecision::StopForReply`]: the work is on GitHub and a
/// reply continues it. Rules 1 to 4 stop it as any other run.
#[allow(clippy::too_many_arguments)]
pub fn continuation_decision(
    cancelled: bool,
    oom_killed: bool,
    has_pull_request: bool,
    stopped_at_limit: bool,
    needs_you: bool,
    checkpoint: Result<&crate::hostrun::sys::Checkpoint, &str>,
    current_link: u32,
    max_continuations: u32,
    previous: Option<(&str, &str)>,
) -> ContinuationDecision {
    use ContinuationDecision::{Continue, ContinueOnPullRequest, Stop, StopForReply};
    if cancelled {
        return Stop("the run was cancelled".into());
    }
    if oom_killed {
        return Stop("the pod was killed for memory".into());
    }
    if !stopped_at_limit {
        return Stop("did not stop at its time limit".into());
    }
    if needs_you {
        return Stop("the agent asked a question (NEEDS YOU)".into());
    }
    let stop = |why: String| {
        if has_pull_request {
            StopForReply(why)
        } else {
            Stop(why)
        }
    };
    let cp = match checkpoint {
        Ok(cp) => cp,
        Err(reason) => return stop(reason.to_string()),
    };
    if current_link >= max_continuations {
        return stop(format!(
            "link {current_link} is already max_continuations ({max_continuations})"
        ));
    }
    if let Some((previous_id, previous_tree)) = previous {
        if previous_tree == cp.tree {
            return stop(format!("no progress since {previous_id}"));
        }
    }
    let link = current_link + 1;
    if has_pull_request {
        ContinueOnPullRequest { link }
    } else {
        Continue { link }
    }
}

/// The review mode of a capped run's continuation on its pull request (DJ67): the mode a reply
/// to the run gives its next Job ([`record_job_after`]), so the Job continues the pushed branch
/// and its open pull request. Held while the run's review is not answered
/// ([`ReviewMode::ContinueHold`]), else [`ReviewMode::Answer`].
pub fn pull_request_continuation_review(capped: Option<ReviewMode>) -> ReviewMode {
    match capped {
        Some(ReviewMode::Hold | ReviewMode::ContinueHold) => ReviewMode::ContinueHold,
        Some(ReviewMode::Answer) | None => ReviewMode::Answer,
    }
}

/// Whether `report` says the run stopped at its time limit: the companion entrypoint change's
/// own `stopped_at_limit` key, else the agent timeout's own failure wording, else a SIGTERM the
/// Job's own deadline explains (`DeadlineExceeded`).
pub fn stopped_at_time_limit(report: &super::DevJobReport, failure_reason: Option<&str>) -> bool {
    if report.extra.contains_key("stopped_at_limit") {
        return true;
    }
    let Some(f) = &report.failure else {
        return false;
    };
    if f.starts_with("agent hit the") && f.contains("wall clock limit") {
        return true;
    }
    f.contains("stopped (SIGTERM)")
        && failure_reason.is_some_and(|r| r.starts_with("DeadlineExceeded"))
}

/// `### Continuation`, as a whole line: where [`strip_continuation_section`] cuts.
pub const CONTINUATION_HEADER: &str = "### Continuation";

/// `prompt` with any `### Continuation` section (that line to the end) removed, so a resumed
/// prompt never carries two.
pub fn strip_continuation_section(prompt: &str) -> String {
    let mut offset = 0;
    for line in prompt.split_inclusive('\n') {
        let trimmed = line.strip_suffix('\n').unwrap_or(line);
        if trimmed == CONTINUATION_HEADER {
            return prompt[..offset].trim_end().to_string();
        }
        offset += line.len();
    }
    prompt.trim_end().to_string()
}

/// What [`continuation_prompt`] fills into its pinned text.
pub struct ContinuationPromptInput<'a> {
    /// The new Job's own link number (the next one after the run that capped).
    pub link: u32,
    pub max: u32,
    /// The chain's first run's id.
    pub root: &'a str,
    /// The run id of the attempt that just hit its limit.
    pub previous: &'a str,
    /// The previous attempt's own `timeout_minutes`.
    pub minutes: u64,
    pub branch: &'a str,
    /// The checkpoint commit's sha.
    pub sha: &'a str,
    /// The run's base branch, merged first ([`crate::hostrun::mergebase`]).
    pub base: &'a str,
    /// What a round is told while its base is red
    /// ([`crate::hostrun::mainhealth::MainHealth::sentence`]).
    pub main_red_note: Option<&'a str>,
}

/// The continuation's prompt: `base_prompt` (the ConfigMap's `prompt.md`, already the full cloud
/// prompt) with any earlier `### Continuation` section stripped, then this one appended. Exactly
/// this text (the DJ29 prompt's step 9), so the tests pin it. The section starts with the merge
/// of the base every round starts with, said nowhere else in the prompt, and the red base's note
/// is in it unless the prompt already has it.
pub fn continuation_prompt(base_prompt: &str, p: &ContinuationPromptInput) -> String {
    // What an earlier round's section said of the merge goes: this section says it.
    let stripped = crate::hostrun::mergebase::without_merge_base_first(
        &strip_continuation_section(base_prompt),
        p.base,
    );
    let text = format!(
        "{stripped}\n\n{CONTINUATION_HEADER}\n\n\
         {first} Commit the uncommitted changes in the work tree before that merge.\n\n\
         This is continuation {link} of at most {max} of cloud run {root}. The attempt before \
         this one ({previous}) reached its {minutes} minute time limit before it finished, and \
         its work was saved: your branch {branch} starts from its checkpoint {sha}, with its \
         commits on the branch and its uncommitted changes in the work tree. If the environment \
         variable JESSE_PROGRESS_FILE names a file that exists, read it first: it says what the \
         earlier attempts finished and what they meant to do next. Continue the task above from \
         there. Do not start over, and do not redo work that is already committed and passing. \
         Keep that file up to date as you go (what is done, what is next), never put this \
         prompt's text or any secret in it, because it is pushed to the repository with your \
         checkpoints, and commit after each step you finish: you have the same time limit.\n",
        link = p.link,
        max = p.max,
        root = p.root,
        previous = p.previous,
        minutes = p.minutes,
        branch = p.branch,
        sha = p.sha,
        first = crate::hostrun::mergebase::merge_base_first(p.base),
    );
    match p.main_red_note {
        Some(note) => crate::hostrun::runner::with_main_red_note(&text, note),
        None => text,
    }
}

// ---- WHAT THE AGENT IS TOLD ---------------------------------------------------------------

/// The section appended to a cloud run's prompt: where it runs, what it may not do, and that the
/// Job, not it, pushes, opens the pull request and merges. A `held` Job (a reviewed run's round
/// before its review is answered, [`ReviewMode::Hold`] or [`ReviewMode::ContinueHold`]) of a run
/// that merges at green says a further round merges; one of a run that never merges says so as
/// any such Job does. Exactly this text, so the tests pin it.
pub fn cloud_paragraph(
    run_id: &str,
    repo: &str,
    branch: &str,
    merge: &MergeDecision,
    held: bool,
) -> String {
    let merge_sentence = match merge {
        // A held Job of a run that will merge: a further round of the run merges, not this Job.
        MergeDecision::AtGreen if held => "and leaves it open as a draft for a further round of \
                                           this run, which merges it once every CI run on its \
                                           head is green"
            .to_string(),
        MergeDecision::AtGreen => {
            "and merges it once every CI run on its exact head commit has passed: never while one \
             is pending or has failed, and never by pushing to main"
                .to_string()
        }
        MergeDecision::No => "and leaves it open for Jeremy: this run does not merge".to_string(),
        MergeDecision::Denied(p) => format!(
            "and leaves it open for Jeremy: {repo} is on the merge deny list ({p}), so it never \
             merges automatically"
        ),
    };
    format!(
        "### Run ID and report\n\n\
         You are running in the cloud as dev job {run_id} on kc1, in a fresh clone of {repo} on \
         branch {branch}, cut from a freshly fetched origin/main. Wherever the prompt above names \
         another machine, host, user or directory to work in, this clone replaces it. Nothing \
         that exists only on the Mac Studio is here: not its LAN, its keychain, kc-burst, a \
         local/ repository or another checkout. If the work needs one of those, stop and say so \
         in your report.\n\n\
         You have no GitHub credential. Do not push, open a pull request or merge, and do not \
         try: commit your work on this branch and exit. Wherever the prompt above asks you to \
         open a pull request, wait for CI or merge, that is done for you after you exit: the job \
         rebases your branch onto a freshly fetched origin/main (other runs may be working on \
         this repository at the same time, and one may have merged since you started), runs its \
         test command, pushes the branch, opens a pull request titled [{run_id}] and the first \
         line of {PR_TITLE_FILE} if you write one, {merge_sentence}. Merging origin/main into your \
         own branch is not one of these: when you are told to, do it, and commit it. If `git fetch \
         origin` is refused because you have no credential, merge the origin/main this clone \
         already has, fetched when the job started. So run every check the \
         prompt names yourself before you exit, and keep everything you create inside this clone \
         or the system temporary directory.\n\n\
         When you finish, or stop early, write your complete report, the same text you would \
         answer with, to the file named in the environment variable JESSE_RUN_REPORT ({RUN_REPORT_FILE}), \
         then answer as usual. Nobody can answer you while this run lasts: if you need a \
         decision from Jeremy to continue, stop, make the first line of that report NEEDS YOU: \
         followed by the one question, and end the run. His answer comes to a further run of \
         this task, on the same branch and pull request.\n"
    )
}

/// The prompt a cloud Job receives: the draft's section (or the free prompt) and then
/// [`cloud_paragraph`], `held` as it says.
pub fn cloud_prompt(
    prompt: &str,
    run_id: &str,
    repo: &str,
    branch: &str,
    merge: &MergeDecision,
    held: bool,
) -> String {
    format!(
        "{}\n\n{}",
        prompt.trim_end(),
        cloud_paragraph(run_id, repo, branch, merge, held)
    )
}

/// A run id a Job label can carry: [`valid_label_value`].
pub fn valid_run_id(id: &str) -> bool {
    valid_label_value(id)
}

// ---- SLOTS -----------------------------------------------------------------------------

/// Whether a new cloud run may be added at all: active plus queued under `max`. Used by the drain,
/// which must not pile Studio runs into the cloud's own queue.
pub fn cloud_slot_free(views: &[super::JobView], max: usize) -> bool {
    let live = views
        .iter()
        .filter(|v| v.is_active() || v.is_queued())
        .count();
    live < max
}

/// Where queued cloud Jobs go this pass ([`cloud_resumable`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Placement {
    /// Each Job to resume with the worker (node name) it is pinned to, oldest Job first.
    pub resume: Vec<(String, String)>,
    /// Idle ready workers too old for every queued Job that found no worker: they do not count
    /// as capacity for the queue, so [`plan_pass`] starts fresh workers in their place.
    pub spent: Vec<String>,
}

/// The queued cloud Jobs to resume now, oldest first: as many as [`super::to_resume`] allows
/// under the cap, each matched to an idle ready worker whose [`remaining_life`] covers the
/// Job's own `activeDeadlineSeconds` — because Kubernetes starts that clock on resume, a worker
/// that cannot live that long would be reaped mid run. The resume pins the Job's pod to that
/// worker ([`pin_to_worker`]), since another idle worker, too old for it, is otherwise as
/// eligible to the scheduler. Every released Job without a worker yet (`unplaced`) takes one of
/// `idle_ready` first, by count. A Job no idle worker's remaining life covers stays queued, and
/// the idle workers left unmatched are named [`Placement::spent`].
pub fn cloud_resumable(
    views: &[super::JobView],
    max: usize,
    idle_ready: &[PoolWorker],
    unplaced: usize,
    worker_life_minutes: u64,
) -> Placement {
    let mut lives: Vec<(&str, Duration)> = idle_ready
        .iter()
        .skip(unplaced)
        .map(|w| (w.name.as_str(), remaining_life(w, worker_life_minutes)))
        .collect();
    let mut out = Placement::default();
    let mut short = false;
    for name in super::to_resume(views, max) {
        let Some(view) = views.iter().find(|v| v.name == name) else {
            continue;
        };
        let deadline = Duration::from_secs(view.active_deadline_secs.unwrap_or(0).max(0) as u64);
        let Some(pos) = lives.iter().position(|(_, life)| *life >= deadline) else {
            short = true;
            continue;
        };
        let (worker, _) = lives.remove(pos);
        out.resume.push((name, worker.to_string()));
    }
    // Any worker still unmatched covers none of the Jobs that found no worker: each of them
    // looked at every worker left.
    if short {
        out.spent = lives.into_iter().map(|(w, _)| w.to_string()).collect();
    }
    out
}

/// The merge patch that resumes a queued cloud Job onto `worker` alone: a required node affinity
/// on the node's name. Kubernetes lets a suspended Job that never started change its pod
/// template's node affinity, so the pin and the resume go in one patch.
pub fn pin_to_worker(worker: &str) -> Value {
    json!({ "spec": {
        "suspend": false,
        "template": { "spec": { "affinity": { "nodeAffinity": {
            "requiredDuringSchedulingIgnoredDuringExecution": { "nodeSelectorTerms": [
                { "matchFields": [
                    { "key": "metadata.name", "operator": "In", "values": [worker] }
                ] }
            ] }
        } } } }
    } })
}

// ---- BURST WORKERS -------------------------------------------------------------------------

/// One dev job worker, as a pass sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolWorker {
    /// The node (and droplet) name, `kcb-<run>-1`.
    pub name: String,
    /// kc-burst's run id, which `down` and `extend` take.
    pub run: String,
    pub ready: bool,
    /// An unfinished dev job pod is bound to it.
    pub busy: bool,
    /// How long it has had no dev job pod ([`IdleClock`]); zero while busy.
    pub idle_for: Duration,
    /// Time to its expiry, when kc-burst knows it.
    pub expires_in: Option<Duration>,
    /// How long since `kc-burst up` created it, when kc-burst knows it (`age_seconds`).
    pub age: Option<Duration>,
    /// The time the Job on it has left to its deadline ([`job_time_left`]); `None` while no
    /// released, unfinished Job holds it, and then it is never extended.
    pub job_left: Option<Duration>,
}

/// A worker's life left to give a new Job: [`CloudSettings::worker_life_minutes`] minus its
/// [`PoolWorker::age`]. When kc-burst did not report an age, the worker cannot be assumed to
/// outlive what it has already been granted, so its current `expires` stands in.
pub fn remaining_life(w: &PoolWorker, worker_life_minutes: u64) -> Duration {
    match w.age {
        Some(age) => Duration::from_secs(worker_life_minutes * 60).saturating_sub(age),
        None => w.expires_in.unwrap_or(Duration::ZERO),
    }
}

/// A pod that has not finished: it holds, or is about to hold, its worker.
pub fn pod_live(p: &Pod) -> bool {
    !matches!(
        p.status.as_ref().and_then(|s| s.phase.as_deref()),
        Some("Succeeded") | Some("Failed")
    )
}

/// The worker (node name) a cloud Job's pod is pinned to by [`pin_to_worker`]: the single
/// value of its pod template's required node affinity on `metadata.name`. `None` for a Job
/// that was never resumed (or never pinned).
pub fn pinned_worker(job: &Job) -> Option<String> {
    job.spec
        .as_ref()?
        .template
        .spec
        .as_ref()?
        .affinity
        .as_ref()?
        .node_affinity
        .as_ref()?
        .required_during_scheduling_ignored_during_execution
        .as_ref()?
        .node_selector_terms
        .iter()
        .flat_map(|t| t.match_fields.iter().flatten())
        .find(|r| r.key == "metadata.name" && r.operator == "In")
        .and_then(|r| r.values.as_ref()?.first().cloned())
}

/// The workers (node names) a pass must treat as taken: every one a live dev job pod is bound
/// to, and every one a released, unfinished Job is pinned to ([`pinned_worker`]). The second is
/// what keeps a worker alive between a resume and its pod being bound: the pod may wait on the
/// quota or the scheduler for minutes, and the worker, idle since it joined, would otherwise
/// look long idle and be stopped, leaving the pod pinned to a node that no longer exists until
/// the Job's deadline (B347, B348, B326's continuation, 2026-11-28 to 30).
pub fn busy_workers(pods: &[Pod], jobs: &[(Job, JobView)]) -> HashSet<String> {
    pods.iter()
        .filter(|p| pod_live(p))
        .filter_map(|p| p.spec.as_ref().and_then(|s| s.node_name.clone()))
        .chain(
            jobs.iter()
                .filter(|(_, v)| v.is_active())
                .filter_map(|(j, _)| pinned_worker(j)),
        )
        .collect()
}

/// The released, unfinished Jobs pinned to a worker that is no longer a node (`nodes`), with no
/// pod running: stopped as idle, or reaped by kc-burst at its TTL. Such a Job can never run
/// again, since its pod may only go to that worker; left alone it waits for its deadline, hours
/// later, with no pod and no log. Each as (Job name, worker).
pub fn lost_worker_jobs(
    jobs: &[(Job, JobView)],
    pods: &[Pod],
    nodes: &HashSet<String>,
) -> Vec<(String, String)> {
    jobs.iter()
        .filter(|(_, v)| v.is_active() && !v.cancelled)
        .filter(|(j, _)| {
            j.metadata
                .annotations
                .as_ref()
                .is_none_or(|a| !a.contains_key(ANN_LOST_WORKER))
        })
        .filter_map(|(j, v)| Some((v.name.clone(), pinned_worker(j)?)))
        .filter(|(_, w)| !nodes.contains(w))
        .filter(|(name, _)| {
            !pods.iter().any(|p| {
                pod_live(p)
                    && p.status.as_ref().and_then(|s| s.phase.as_deref()) == Some("Running")
                    && p.metadata
                        .labels
                        .as_ref()
                        .and_then(|l| l.get(super::POD_JOB_LABEL))
                        == Some(name)
            })
        })
        .collect()
}

/// The failure line of a Job the bridge ended for a lost worker ([`ANN_LOST_WORKER`]).
pub fn lost_worker_failure(worker: &str) -> String {
    format!(
        "its worker {worker} is gone (stopped or reaped by kc-burst) and its pod may run on no \
         other, so the bridge ended the run instead of letting it wait for its deadline"
    )
}

/// `workers` with every one a Job is resumed onto this pass (`resume`, as [`Placement::resume`])
/// no longer idle, so the same pass's plan never stops it. Not busy either: the resume admitted
/// its worst case extensions against the cap, and from the next pass on, with the Job pinned to
/// it, it is busy and extended like any other.
pub fn with_resumed_not_idle(
    workers: Vec<PoolWorker>,
    resume: &[(String, String)],
) -> Vec<PoolWorker> {
    workers
        .into_iter()
        .map(|mut w| {
            if resume.iter().any(|(_, n)| *n == w.name) {
                w.idle_for = Duration::ZERO;
            }
            w
        })
        .collect()
}

/// What one pass asks kc-burst for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BurstPlan {
    /// Workers to start, one `up 1` each.
    pub up: usize,
    /// kc-burst runs to stop.
    pub down: Vec<String>,
    /// kc-burst runs to extend by [`EXTEND_BY`].
    pub extend: Vec<String>,
}

/// The pool's plan. `demand` is the cloud Jobs that are active or queued; `starting` the `up`s
/// already in flight. One worker per slot, never more than `max`:
///
/// - start until workers plus starting meet `min(demand, max)`;
/// - stop an idle worker once it has been idle `idle_after` and there are more workers than
///   wanted (a queued run keeps one, since it counts in `demand`);
/// - extend a worker a Job holds ([`PoolWorker::job_left`]) within [`EXTEND_WITHIN`] of its
///   expiry. A worker with no Job on it is never extended, including one busy only with a pod
///   that outlived its Job (a node gone bad can keep such a pod running for ever).
pub fn plan_burst(
    workers: &[PoolWorker],
    starting: usize,
    demand: usize,
    max: usize,
    idle_after: Duration,
) -> BurstPlan {
    let wanted = demand.min(max);
    let have = workers.len() + starting;
    let up = wanted.saturating_sub(have);
    let mut surplus = have.saturating_sub(wanted);
    let mut down = Vec::new();
    // Longest idle first, so the plan is the same whatever order the nodes were listed in.
    let mut idle: Vec<&PoolWorker> = workers
        .iter()
        .filter(|w| !w.busy && w.idle_for >= idle_after)
        .collect();
    idle.sort_by(|a, b| b.idle_for.cmp(&a.idle_for).then(a.name.cmp(&b.name)));
    for w in idle {
        if surplus == 0 {
            break;
        }
        down.push(w.run.clone());
        surplus -= 1;
    }
    let extend = workers
        .iter()
        .filter(|w| {
            w.busy && w.job_left.is_some() && w.expires_in.is_some_and(|e| e <= EXTEND_WITHIN)
        })
        .map(|w| w.run.clone())
        .collect();
    BurstPlan { up, down, extend }
}

/// [`plan_burst`] with the [`Placement::spent`] workers left out of the capacity it counts, so
/// a queued Job too long for every idle worker gets a fresh one rather than waiting for an old
/// one to expire. A spent worker is stopped once idle [`CloudSettings::idle_minutes`], like any
/// other idle worker no run wants.
pub fn plan_pass(
    workers: &[PoolWorker],
    spent: &[String],
    starting: usize,
    demand: usize,
    max: usize,
    idle_after: Duration,
) -> BurstPlan {
    let (spent, usable): (Vec<PoolWorker>, Vec<PoolWorker>) = workers
        .iter()
        .cloned()
        .partition(|w| spent.contains(&w.name));
    let mut plan = plan_burst(&usable, starting, demand, max, idle_after);
    plan.down.extend(
        spent
            .iter()
            .filter(|w| !w.busy && w.idle_for >= idle_after)
            .map(|w| w.run.clone()),
    );
    plan
}

/// How long each worker has had no dev job pod, on tokio's clock (so a test pauses it). Memory
/// only: a restarted bridge counts idleness from its first pass, which only delays a stop, and
/// kc-burst's own TTL ends a worker in any case.
#[derive(Debug, Default)]
pub struct IdleClock {
    since: HashMap<String, tokio::time::Instant>,
}

impl IdleClock {
    /// Record a pass: a busy worker is not idle; an idle one keeps the instant it was first seen
    /// idle. Workers no longer listed are forgotten. Returns each worker's idle time.
    pub fn observe(&mut self, workers: &[(String, bool)]) -> BTreeMap<String, Duration> {
        let now = tokio::time::Instant::now();
        self.since
            .retain(|k, _| workers.iter().any(|(n, busy)| n == k && !busy));
        let mut out = BTreeMap::new();
        for (name, busy) in workers {
            if *busy {
                out.insert(name.clone(), Duration::ZERO);
            } else {
                let since = *self.since.entry(name.clone()).or_insert(now);
                out.insert(name.clone(), now.saturating_duration_since(since));
            }
        }
        out
    }
}

/// What the workers this bridge started have spent today, against the daily cap. Kept in a
/// file so a restart does not reset it. A ledger written before 0.235.0 may still carry a
/// `prepaid` map; it is ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    /// `YYYY-MM-DD`, local time.
    pub day: String,
    pub committed_eur: f64,
    /// When this pool's `land_rounds_only` was first seen on (DJ74, RFC 3339): the start of
    /// the trial `devjob_list` reports. Cleared when the key is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub land_rounds_since: Option<String>,
}

/// The worker time, in seconds, that extensions can still add to a worker that expires in
/// `expires_in` while a Job with `left` to its deadline holds it. `kc-burst extend` moves the
/// expiry to now plus [`EXTEND_BY`], and a busy worker is extended once within
/// [`EXTEND_WITHIN`] of its expiry, so the last extension comes before the Job's end (its
/// deadline plus the pod's [`CHECKPOINT_GRACE_SECS`]) and the worker's final expiry is before
/// that end plus [`EXTEND_BY`]. What extensions add is at most that final expiry less the one
/// it has now, plus [`EXTEND_MARGIN`]; none at all when it already expires [`EXTEND_WITHIN`]
/// and the margin after the end. Not rounded: an extension that adds `x` lowers it by exactly
/// `x`, and time passing leaves it as it is, so a run's reserve never grows. With no expiry
/// known, from now.
pub fn extension_secs(expires_in: Option<Duration>, left: Duration) -> u64 {
    let end = left + Duration::from_secs(CHECKPOINT_GRACE_SECS) + EXTEND_MARGIN;
    let have = expires_in.unwrap_or(Duration::ZERO);
    if have >= end + EXTEND_WITHIN {
        return 0;
    }
    (end + EXTEND_BY).saturating_sub(have).as_secs()
}

/// What one extension of a worker that expires in `expires_in` adds: `kc-burst extend` moves
/// its expiry to now plus [`EXTEND_BY`]. With no expiry known, a whole [`EXTEND_BY`].
pub fn extension_added_secs(expires_in: Option<Duration>) -> u64 {
    EXTEND_BY
        .saturating_sub(expires_in.unwrap_or(Duration::ZERO))
        .as_secs()
}

/// The worker time the workers holding a Job may still be extended by, together
/// ([`extension_secs`], from [`PoolWorker::job_left`]): the reserve of the runs already
/// admitted. Computed from what a pass sees, never stored, so a run that ends frees its reserve
/// in the next pass. A worker with no Job on it reserves nothing, and is never extended.
pub fn reserve_secs(workers: &[PoolWorker]) -> u64 {
    workers
        .iter()
        .filter_map(|w| Some(extension_secs(w.expires_in, w.job_left?)))
        .sum()
}

/// The reserve a pass admits against, in worker seconds: [`reserve_secs`] of the running and
/// pinned Jobs, plus the worst case of each run admitted since (this pass, or a worker still
/// starting).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reserve {
    secs: u64,
}

impl Reserve {
    pub fn of(workers: &[PoolWorker]) -> Reserve {
        Reserve {
            secs: reserve_secs(workers),
        }
    }

    pub fn secs(&self) -> u64 {
        self.secs
    }

    /// In EUR, at `hourly` ([`CloudSettings::hourly_cost_eur`]).
    pub fn eur(&self, hourly: f64) -> f64 {
        secs_eur(self.secs, hourly)
    }

    /// A run admitted, which may need `secs` of extension.
    pub fn admit(&mut self, secs: u64) {
        self.secs += secs;
    }
}

/// `secs` of one worker at `hourly`, in EUR.
pub fn secs_eur(secs: u64, hourly: f64) -> f64 {
    secs as f64 * hourly / 3600.0
}

/// The time each worker's Job has left to its deadline, by worker (node) name: every released,
/// unfinished Job on the worker it is pinned to ([`pinned_worker`]) or, for one never pinned,
/// the worker its live pod is bound to. A Job Kubernetes has not started the clock of yet
/// (`started_ms` unset) has its whole `activeDeadlineSeconds` left. A Job with no deadline is
/// left out; a worker with two keeps the longer.
pub fn job_time_left(
    jobs: &[(Job, JobView)],
    pods: &[Pod],
    now_ms: u64,
) -> HashMap<String, Duration> {
    let mut out: HashMap<String, Duration> = HashMap::new();
    for (job, v) in jobs.iter().filter(|(_, v)| v.is_active()) {
        let Some(deadline) = v.active_deadline_secs.filter(|d| *d > 0) else {
            continue;
        };
        let worker = pinned_worker(job).or_else(|| {
            pods.iter()
                .filter(|p| pod_live(p))
                .filter(|p| {
                    p.metadata
                        .labels
                        .as_ref()
                        .and_then(|l| l.get(super::POD_JOB_LABEL))
                        == Some(&v.name)
                })
                .find_map(|p| p.spec.as_ref().and_then(|s| s.node_name.clone()))
        });
        let Some(worker) = worker else {
            continue;
        };
        let deadline_ms = deadline as u64 * 1000;
        let left_ms = match v.started_ms {
            Some(start) => (start + deadline_ms).saturating_sub(now_ms),
            None => deadline_ms,
        };
        let left = Duration::from_millis(left_ms);
        let e = out.entry(worker).or_default();
        *e = (*e).max(left);
    }
    out
}

impl Ledger {
    /// Roll over to `day`: a new day starts at zero.
    fn roll(&mut self, day: &str) {
        if self.day != day {
            self.day = day.to_string();
            self.committed_eur = 0.0;
        }
    }

    /// Commit `cost` for `day` if it keeps the day within `cap`. A new day starts at zero.
    pub fn try_commit(&mut self, day: &str, cost: f64, cap: f64) -> bool {
        self.admit(day, cost, 0.0, cap)
    }

    /// Admit a run: commit `cost` (an `up`, or nothing for a resume) for `day` only when it,
    /// `reserve` (the worst case extensions of every run already admitted and of this one) and
    /// what the day has already spent fit within `cap`. Refused, it commits nothing.
    pub fn admit(&mut self, day: &str, cost: f64, reserve: f64, cap: f64) -> bool {
        self.roll(day);
        if self.committed_eur + cost + reserve > cap + 1e-9 {
            return false;
        }
        self.committed_eur += cost;
        true
    }

    /// Record `cost` spent on `day` with no cap check: an extension of a worker a Job holds,
    /// which is never refused. `true` when the day is now past `cap`.
    pub fn charge(&mut self, day: &str, cost: f64, cap: f64) -> bool {
        self.roll(day);
        self.committed_eur += cost;
        self.committed_eur > cap + 1e-9
    }

    /// What `day` has spent so far.
    pub fn committed_on(&self, day: &str) -> f64 {
        if self.day == day {
            self.committed_eur
        } else {
            0.0
        }
    }

    /// Give back `cost` (an `up` that created nothing), on the same day only.
    pub fn refund(&mut self, day: &str, cost: f64) {
        if self.day == day {
            self.committed_eur = (self.committed_eur - cost).max(0.0);
        }
    }

    pub fn load(path: &Path) -> Ledger {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::write_atomic(path, &bytes)
            .map_err(|e| format!("could not write {}: {e}", path.display()))
    }
}

/// One worker as `kc-burst status --json` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct BurstWorker {
    pub name: String,
    pub run: String,
    /// Unix seconds.
    pub expires: Option<u64>,
    /// Seconds since `kc-burst up` created it.
    pub age_seconds: Option<u64>,
    pub cost_so_far_eur: f64,
}

/// Parse `kc-burst --json status`: one object per worker, then a summary line with `workers`.
pub fn parse_status(out: &str) -> Vec<BurstWorker> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v.get("name").is_some() && v.get("run").is_some())
        .map(|v| BurstWorker {
            name: v["name"].as_str().unwrap_or_default().to_string(),
            run: v["run"].as_str().unwrap_or_default().to_string(),
            expires: v["expires"].as_u64(),
            age_seconds: v["age_seconds"].as_u64(),
            cost_so_far_eur: v["cost_so_far_eur"].as_f64().unwrap_or(0.0),
        })
        .collect()
}

/// The run id `kc-burst --json up` printed: the `run` of its worker lines.
pub fn parse_up(out: &str) -> Option<String> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find_map(|v| v.get("run").and_then(|r| r.as_str()).map(str::to_string))
        .filter(|r| !r.is_empty())
}

type BurstFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

/// kc-burst, as the cloud uses it. The CLI in production, a recorder in tests.
pub trait Burst: Send + Sync {
    /// `up 1` in the dev job pool: the new run's id.
    fn up(&self, size: &str, ttl_minutes: u64) -> BurstFuture<'_, String>;
    fn down(&self, run: &str) -> BurstFuture<'_, ()>;
    fn extend(&self, run: &str, ttl: Duration) -> BurstFuture<'_, ()>;
    fn status(&self) -> BurstFuture<'_, Vec<BurstWorker>>;
}

/// The `kc-burst` CLI on the Studio, with its own config and credentials
/// (`~/.config/kc-burst/config.toml`). The bridge reads none of them.
pub struct KcBurstCli {
    pub path: PathBuf,
}

impl KcBurstCli {
    async fn run(&self, args: Vec<String>, limit: Duration) -> Result<String, String> {
        let mut cmd = tokio::process::Command::new(&self.path);
        cmd.arg("--json").args(&args).kill_on_drop(true);
        cmd.stdin(std::process::Stdio::null());
        let out = tokio::time::timeout(limit, cmd.output())
            .await
            .map_err(|_| format!("kc-burst {} took over {}s", args.join(" "), limit.as_secs()))?
            .map_err(|e| format!("kc-burst {}: {e}", args.join(" ")))?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() {
            Ok(stdout)
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let last = stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            Err(format!(
                "kc-burst {} exited {}: {last}",
                args.join(" "),
                out.status
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "by a signal".into())
            ))
        }
    }
}

impl Burst for KcBurstCli {
    fn up(&self, size: &str, ttl_minutes: u64) -> BurstFuture<'_, String> {
        let args = vec![
            "up".into(),
            "1".into(),
            "--ttl".into(),
            format!("{ttl_minutes}m"),
            "--size".into(),
            size.to_string(),
            "--label".into(),
            format!("{POOL_LABEL}={POOL_VALUE}"),
        ];
        Box::pin(async move {
            let out = self.run(args, Duration::from_secs(20 * 60)).await?;
            parse_up(&out).ok_or_else(|| "kc-burst up printed no run id".to_string())
        })
    }

    fn down(&self, run: &str) -> BurstFuture<'_, ()> {
        let args = vec!["down".into(), "--run".into(), run.to_string()];
        Box::pin(async move {
            self.run(args, Duration::from_secs(10 * 60))
                .await
                .map(|_| ())
        })
    }

    fn extend(&self, run: &str, ttl: Duration) -> BurstFuture<'_, ()> {
        let args = vec![
            "extend".into(),
            "--run".into(),
            run.to_string(),
            "--ttl".into(),
            format!("{}m", ttl.as_secs() / 60),
        ];
        Box::pin(async move {
            self.run(args, Duration::from_secs(2 * 60))
                .await
                .map(|_| ())
        })
    }

    fn status(&self) -> BurstFuture<'_, Vec<BurstWorker>> {
        Box::pin(async move {
            let out = self
                .run(vec!["status".into()], Duration::from_secs(2 * 60))
                .await?;
            Ok(parse_status(&out))
        })
    }
}

// ---- THE RUNTIME ---------------------------------------------------------------------------

/// Why a pool's queued runs wait while it has no dev-agent image yet (DJ61).
pub const IMAGE_SMOKE_REASON: &str =
    "waiting for image smoke: no dev-agent image has passed its smoke check yet";

/// The cloud server's own state: settings, the kc-burst driver, and what a pass remembers. None
/// of it is run state (that is the cluster's); a restart loses only idle times and a backoff.
pub struct CloudRuntime {
    pub settings: CloudSettings,
    burst: Arc<dyn Burst>,
    idle: Mutex<IdleClock>,
    /// `up`s in flight.
    starting: Arc<AtomicUsize>,
    /// The last refused `up`, and when: no other is tried for [`UP_RETRY`].
    last_up_error: Arc<Mutex<Option<(tokio::time::Instant, String)>>>,
    /// Why queued runs wait, as the last pass saw it.
    blocked: Mutex<Option<String>>,
    /// Serialises the ledger's read, commit and write.
    ledger: Arc<Mutex<()>>,
    /// When each Job's pinned worker was first seen gone ([`lost_worker_jobs`]).
    lost_since: Mutex<HashMap<String, tokio::time::Instant>>,
    /// Extension spend the ledger file could not be written with yet: counted as spent today,
    /// and written with the next charge that can be.
    unrecorded: Mutex<f64>,
    /// The image channel (DJ61), shared by every pool's runtime. `None` in a test rig that
    /// names its image itself, and wherever the cloud is built without one.
    pub channel: Option<Arc<channel::ImageChannel>>,
    /// When each Job's pod was first seen unable to pull or start its image.
    pull_since: Mutex<HashMap<String, tokio::time::Instant>>,
    /// What the config earns without being refused ([`CloudPools::warnings`]), for
    /// `devjob_list`. Pool `main`'s runtime only.
    pub warnings: Vec<String>,
    /// The `land_rounds_only` trial's start once read from the ledger ([`Self::land_rounds_since`]):
    /// the key changes only with a restart, so the ledger is read and written once per runtime.
    trial_since: Mutex<Option<Option<u64>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Today, local time, as the ledger names a day.
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

impl CloudRuntime {
    pub fn new(settings: CloudSettings, burst: Arc<dyn Burst>) -> CloudRuntime {
        CloudRuntime {
            settings,
            burst,
            idle: Mutex::new(IdleClock::default()),
            starting: Arc::new(AtomicUsize::new(0)),
            last_up_error: Arc::new(Mutex::new(None)),
            blocked: Mutex::new(None),
            ledger: Arc::new(Mutex::new(())),
            lost_since: Mutex::new(HashMap::new()),
            unrecorded: Mutex::new(0.0),
            channel: None,
            pull_since: Mutex::new(HashMap::new()),
            warnings: Vec::new(),
            trial_since: Mutex::new(None),
        }
    }

    /// `devjob_list`'s and `devjob_status`'s `image` for this pool: what its new Jobs take
    /// and why, and the channel's candidate, smoke, `bad` list and repairs.
    pub fn image_json(&self, fallback: &str) -> Value {
        let pin = self.settings.image_pin.as_deref();
        match &self.channel {
            Some(c) => c.pool_json(pin),
            None => json!({
                "in_use": self.image_for(fallback).map(|c| c.reference),
                "why": "pin",
            }),
        }
    }

    /// The image a new Job runs: `kept`, a continuation's previous Job's, so a Job keeps its
    /// image for its life; else this pool's choice now ([`Self::image_for`]). `Err` while
    /// there is none.
    pub fn resolve_image(&self, kept: Option<&str>, fallback: &str) -> Result<String, String> {
        // A continuation keeps its Job's image, unless that image has since been rolled back:
        // then it moves to the pool's choice now, as a new run would.
        let kept = kept.filter(|i| {
            let bad = self.channel.as_ref().is_some_and(|ch| {
                ch.state_ref(|s| channel::digest_of(i).is_some_and(|d| s.is_bad_digest(d)))
            });
            !bad
        });
        match kept {
            Some(i) => Ok(i.to_string()),
            None => self
                .image_for(fallback)
                .map(|c| c.reference)
                .ok_or_else(|| {
                    "no dev-agent image has passed its smoke check yet (waiting for image smoke)"
                        .to_string()
                }),
        }
    }

    /// This runtime with the image channel `channel`.
    pub fn with_channel(mut self, channel: Arc<channel::ImageChannel>) -> CloudRuntime {
        self.channel = Some(channel);
        self
    }

    /// The image this pool's new Jobs take, and why: its `image_pin`, else the channel's
    /// choice, else `fallback` (the server's own image, set only by a test rig or a pin).
    /// `None`: there is no image yet, and runs wait for the first smoke.
    pub fn image_for(&self, fallback: &str) -> Option<channel::ImageChoice> {
        let pin = self.settings.image_pin.as_deref();
        match (&self.channel, pin) {
            (_, Some(p)) => Some(channel::ImageChoice {
                reference: p.to_string(),
                why: channel::ImageWhy::Pin,
            }),
            (Some(c), None) => c.choice(None),
            (None, None) => (!fallback.is_empty()).then(|| channel::ImageChoice {
                reference: fallback.to_string(),
                why: channel::ImageWhy::Pin,
            }),
        }
    }

    /// A further pool's runtime (DJ55): its own settings, ledger and slots, driving the same
    /// kc-burst as `main`'s and sharing its last refused `up`, so a failing kc-burst holds back
    /// every pool's workers alike.
    pub fn sharing(settings: CloudSettings, burst: Arc<dyn Burst>, main: &CloudRuntime) -> Self {
        CloudRuntime {
            last_up_error: main.last_up_error.clone(),
            channel: main.channel.clone(),
            ..CloudRuntime::new(settings, burst)
        }
    }

    /// What `devjob_status` says a queued cloud run waits for.
    pub fn queued_reason(&self) -> String {
        match lock(&self.blocked).clone() {
            Some(why) => format!("queued: {why}"),
            None => "queued: waiting for an idle dev job burst worker on kc1".into(),
        }
    }

    fn up_backoff(&self) -> Option<String> {
        lock(&self.last_up_error)
            .as_ref()
            .filter(|(at, _)| at.elapsed() < UP_RETRY)
            .map(|(_, e)| e.clone())
    }

    /// When this pool's `land_rounds_only` trial began (DJ74), kept in its own ledger: `now`
    /// the first time the key is seen on, and cleared once it is seen off, so turning it on
    /// again starts a new trial. `None` while it is off. A ledger that cannot be written leaves
    /// the trial starting at `now`, and says why.
    pub fn land_rounds_since(&self, now: u64) -> Option<u64> {
        let mut cached = lock(&self.trial_since);
        if let Some(since) = *cached {
            return since;
        }
        let on = self.settings.land_rounds_only;
        let got = with_ledger(&self.ledger, &self.settings, |l| {
            match (on, l.land_rounds_since.as_deref()) {
                (true, Some(s)) => (crate::hostrun::ms_of(s), false),
                (true, None) => {
                    l.land_rounds_since = Some(crate::hostrun::rfc(now));
                    (Some(now), true)
                }
                (false, Some(_)) => {
                    l.land_rounds_since = None;
                    (None, true)
                }
                (false, None) => (None, false),
            }
        });
        let since = match got {
            Ok(since) => since.or(on.then_some(now)),
            Err(e) => {
                eprintln!(
                    "jesse-bridge: devjob cloud pool {}: {e}",
                    self.settings.pool
                );
                on.then_some(now)
            }
        };
        *cached = Some(since);
        since
    }

    /// What today has spent so far: the ledger file, and any spend not written to it yet.
    pub fn committed_today(&self) -> f64 {
        let _held = lock(&self.ledger);
        Ledger::load(&self.settings.ledger).committed_on(&today()) + *lock(&self.unrecorded)
    }

    /// The worst case extension of a run with `deadline` on a fresh worker
    /// ([`extension_secs`]): its TTL less the boot allowance, then the deadline.
    pub fn fresh_worker_secs_for(&self, deadline: Duration) -> u64 {
        extension_secs(
            Some(Duration::from_secs(
                self.settings
                    .burst_ttl_minutes
                    .saturating_sub(BOOT_ALLOWANCE_MINUTES)
                    * 60,
            )),
            deadline,
        )
    }

    /// [`Self::fresh_worker_secs_for`] the longest deadline a cloud run can have: a run not
    /// made yet, whose own deadline is not known.
    pub fn fresh_worker_secs(&self) -> u64 {
        self.fresh_worker_secs_for(Duration::from_secs(self.settings.max_deadline_secs()))
    }

    /// The worst case of a fresh worker for the queued Jobs ([`Self::fresh_worker_secs_for`]
    /// the longest deadline among them; a Job with none counts the longest a cloud run can
    /// have). An `up` is for one of them, so a short run is not priced as the longest possible.
    /// Zero with nothing queued.
    pub fn queued_worker_secs(&self, views: &[JobView]) -> u64 {
        views
            .iter()
            .filter(|v| v.is_queued())
            .map(|v| {
                v.active_deadline_secs
                    .map(|d| d.max(0) as u64)
                    .unwrap_or(self.settings.max_deadline_secs())
            })
            .max()
            .map_or(0, |d| self.fresh_worker_secs_for(Duration::from_secs(d)))
    }

    /// The reserve this pass admits against: [`Reserve::of`] the workers, plus `per_up` for each
    /// `up` still starting, whose Job is not on a worker yet.
    pub fn reserve_of(&self, workers: &[PoolWorker], per_up: u64) -> Reserve {
        let mut r = Reserve::of(workers);
        r.admit(self.starting.load(Ordering::SeqCst) as u64 * per_up);
        r
    }

    /// Admit a run whose own worst case is `cost` committed now plus `secs` of extension,
    /// beside today's spend and `reserve`, against the cap ([`Ledger::admit`]). `Ok(false)`
    /// when it does not fit, committing nothing.
    pub fn admit(&self, cost: f64, reserve: &Reserve, secs: u64) -> Result<bool, String> {
        let hourly = self.settings.hourly_cost_eur;
        let worst = reserve.eur(hourly) + secs_eur(secs, hourly) + *lock(&self.unrecorded);
        let cap = self.settings.daily_cost_cap_eur;
        with_ledger(&self.ledger, &self.settings, |l| {
            let ok = l.admit(&today(), cost, worst, cap);
            (ok, ok && cost > 0.0)
        })
    }

    /// Why a run is not admitted: the cap, today's spend and the reserve, in EUR.
    pub fn cap_reason(&self, reserve: &Reserve) -> String {
        format!(
            "the daily cost cap ({:.2} EUR, [devjob.cloud] daily_cost_cap_eur) is reached: {:.2} EUR committed today and {:.2} EUR reserved for the runs already admitted leave no room for this run's worst case",
            self.settings.daily_cost_cap_eur,
            self.committed_today(),
            reserve.eur(self.settings.hourly_cost_eur),
        )
    }

    /// Record an extension's cost as spent today, with no cap check ([`Ledger::charge`]),
    /// together with any spend an earlier write failed to record. `Ok(true)` when the day is
    /// now past the cap. When the file cannot be written, the cost is kept in memory, counted
    /// as spent by every admission, and written with the next charge.
    fn charge(&self, cost: f64) -> Result<bool, String> {
        let cap = self.settings.daily_cost_cap_eur;
        let mut pending = lock(&self.unrecorded);
        let all = cost + *pending;
        match with_ledger(&self.ledger, &self.settings, |l| {
            (l.charge(&today(), all, cap), true)
        }) {
            Ok(over) => {
                *pending = 0.0;
                Ok(over)
            }
            Err(e) => {
                *pending = all;
                Err(e)
            }
        }
    }

    /// Whether a queued Job could be resumed onto an idle worker now: today's spend and
    /// `reserve` leave room under the cap, before the resume's own extension, which only the
    /// worker it lands on decides ([`Self::admit`] with nothing committed). Writes nothing.
    fn can_resume(&self, reserve: &Reserve) -> bool {
        self.admit(0.0, reserve, 0).unwrap_or(false)
    }

    /// Whether one more worker could be started now: no recent refusal, and a fresh worker's
    /// whole worst case fits beside today's spend and `reserve` ([`Self::admit`]'s check).
    fn can_add_worker(&self, reserve: &Reserve) -> bool {
        if self.up_backoff().is_some() {
            return false;
        }
        let hourly = self.settings.hourly_cost_eur;
        self.committed_today()
            + reserve.eur(hourly)
            + self.settings.up_cost()
            + secs_eur(self.fresh_worker_secs(), hourly)
            <= self.settings.daily_cost_cap_eur + 1e-9
    }
}

/// Run `f` on the ledger file under its lock, saving it when `f` says it changed something.
fn with_ledger<T>(
    m: &Mutex<()>,
    settings: &CloudSettings,
    f: impl FnOnce(&mut Ledger) -> (T, bool),
) -> Result<T, String> {
    let _held = lock(m);
    let mut l = Ledger::load(&settings.ledger);
    let (out, changed) = f(&mut l);
    if changed {
        l.save(&settings.ledger)?;
    }
    Ok(out)
}

fn refund_in(m: &Mutex<()>, settings: &CloudSettings, cost: f64) {
    let _held = lock(m);
    let mut l = Ledger::load(&settings.ledger);
    l.refund(&today(), cost);
    if let Err(e) = l.save(&settings.ledger) {
        eprintln!("jesse-bridge: devjob cloud: {e}");
    }
}

/// A cloud run, resolved: the spec (its prompt already the full cloud prompt), the run id, the
/// merge decision and the strand step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudRun {
    pub spec: DevJobSpec,
    pub run_id: String,
    pub merge: MergeDecision,
    pub strand: Option<StrandRef>,
    /// Set when a requested `timeout_minutes` was reduced to [`CloudSettings::max_timeout_minutes`]
    /// ([`super::timeout_reduced_note`]): what `devjob_start`'s reply tells the caller.
    pub timeout_note: Option<String>,
    /// Set when this run is a further link of its chain: a capped run's continuation
    /// ([`DevJobs::finalize`]'s own creation path), or a run record's further round (a review's
    /// hand off, a reply) the drain makes ([`DevJobs::record_run`]). `None` for a run's first
    /// Job, link 0.
    pub chain: Option<ChainExtras>,
    /// A reviewed run's Job: [`ReviewMode`]. `None` for a run nothing reviews.
    pub review: Option<ReviewMode>,
    /// The image the Job must run (DJ61): a continuation's, its previous Job's, so a run keeps
    /// its image across its Jobs, unless that image was rolled back since
    /// ([`CloudRuntime::resolve_image`]). `None`: the pool's choice now
    /// ([`CloudRuntime::image_for`]).
    pub image: Option<String>,
}

/// What a reviewed run's Job does about its pull request: the entrypoint's `REVIEW`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewMode {
    /// The implementing Job: push and open the pull request as a draft, and stop there, never
    /// merging: the bridge reviews the pushed branch next.
    Hold,
    /// A further round (a review's findings, a reply): continue the run's own branch and open
    /// pull request, then wait, mark ready and merge as any Job does.
    Answer,
    /// A further round of a reviewed run whose review has not been answered (a reply before
    /// the review): continue the run's branch and pull request as [`ReviewMode::Answer`] does,
    /// but never merge; with no branch on origin yet it starts fresh as [`ReviewMode::Hold`]
    /// does.
    ContinueHold,
}

impl ReviewMode {
    pub fn label(self) -> &'static str {
        match self {
            ReviewMode::Hold => "hold",
            ReviewMode::Answer => "answer",
            ReviewMode::ContinueHold => "continue-hold",
        }
    }

    pub fn parse(s: &str) -> Option<ReviewMode> {
        match s {
            "hold" => Some(ReviewMode::Hold),
            "answer" => Some(ReviewMode::Answer),
            "continue-hold" => Some(ReviewMode::ContinueHold),
            _ => None,
        }
    }
}

/// The [`ReviewMode`] a Job was made with ([`ANN_REVIEW`]), carried to its continuation.
pub fn review_mode(job: &k8s_openapi::api::batch::v1::Job) -> Option<ReviewMode> {
    job.metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get(ANN_REVIEW))
        .and_then(|s| ReviewMode::parse(s))
}

/// The heading a run record's further round goes under in its Job's prompt ([`round_prompt`]).
pub const ROUND_HEADER: &str = "### Next round";

/// The prompt of a run record's further round on the cloud: the run's own prompt, then the
/// round's text (a review's hand off, a reply) under [`ROUND_HEADER`]. A pod has no session to
/// resume, so the task comes again with what comes next.
pub fn round_prompt(section: &str, round: &str) -> String {
    format!(
        "{}\n\n{ROUND_HEADER}\n\nAn earlier run of the task above pushed its branch and opened \
         its pull request, still a draft; this run continues it, on the same branch and pull \
         request. What comes next:\n\n{}\n",
        section.trim_end(),
        round.trim()
    )
}

/// A capped run's continuation on the pull request its report names (DJ67): the
/// [`continuation_prompt`], then what is left on that pull request. Exactly this text, so the
/// tests pin it.
pub fn pull_request_continuation_prompt(
    base_prompt: &str,
    p: &ContinuationPromptInput,
    pull_request: &str,
) -> String {
    format!(
        "{}\n\
         The attempt before this one had already pushed {branch} and opened its pull request \
         {pull_request}, which is still open: this run continues it, on the same branch and pull \
         request. Finish the task above, then get CI green on the pull request's head: run every \
         check the task names, fix what fails and commit. Answer any review findings the task \
         above gives you. The merge is not yours to do: when this run merges, it merges the pull \
         request after you exit, as the section above says.\n",
        continuation_prompt(base_prompt, p),
        branch = p.branch,
    )
}

/// [`round_prompt`] for a round whose author is not the previous round's (DJ57): what that
/// round reported goes between the task and what comes next, as a Studio round on a new
/// session is given it ([`crate::hostrun::author::fresh_round_text`]).
pub fn round_prompt_after(section: &str, last_report: &str, round: &str) -> String {
    format!(
        "{}\n\n{ROUND_HEADER}\n\nAn earlier run of the task above pushed its branch and opened \
         its pull request, still a draft; this run continues it, on the same branch and pull \
         request. What the previous round reported:\n\n{}\n\nWhat comes next:\n\n{}\n",
        section.trim_end(),
        last_report.trim(),
        round.trim()
    )
}

/// The run id of link `link` of the chain rooted at `root`: the root itself, then
/// `<root>-c2`, `<root>-c3`, … as DJ29's continuations are named.
pub fn link_run_id(root: &str, link: u32) -> String {
    if link == 0 {
        root.to_string()
    } else {
        format!("{root}-c{}", link + 1)
    }
}

/// The chain place of a run record's further round: the link after the record's last Job
/// (`last`, read from that Job when kc1 still has it), rooted at the record's run id, with the
/// last Job's own link added to the chain it carried.
pub fn next_link(rec: &crate::hostrun::RunRecord, last: Option<&ChainInfo>) -> ChainExtras {
    let root = rec.run_id.clone();
    let ran = rec.cloud.as_ref().map(|c| c.jobs.len() as u32).unwrap_or(0);
    let prev = ran.saturating_sub(1);
    let previous = link_run_id(&root, prev);
    let mut chain = last.map(|c| c.chain.clone()).unwrap_or_default();
    let ended = rec.rounds.iter().rev().find(|r| r.finished_at.is_some());
    chain.push(ChainLink {
        run_id: previous.clone(),
        report_path: ended
            .and_then(|r| r.report_path.clone())
            .unwrap_or_default(),
        outcome: ended
            .and_then(|r| r.outcome)
            .map(|o| o.label().to_string())
            .unwrap_or_else(|| "ended".into()),
        wall_seconds: None,
        checkpoint_sha: None,
        checkpoint_tree: None,
    });
    ChainExtras {
        root,
        link: ran.max(1),
        continuation_of: previous,
        chain_json: serde_json::to_string(&chain).unwrap_or_else(|_| "[]".into()),
    }
}

/// The model a cloud Job runs (DJ72), the one place it is resolved: the run's own when it
/// names one, else, for a Claude Job, its pool's `[devjob.cloud] model` (`claude_model`), read
/// when the Job is built, so a run queued before the setting changed, a continuation and every
/// further round get the setting in force then. Codex, Kimi and Gemini keep what they always
/// had: their own model, else none (Codex and Kimi name theirs in `CODEX_MODEL`, `KIMI_MODEL`).
pub fn cloud_job_model(spec: &DevJobSpec, claude_model: &str) -> Option<String> {
    match (&spec.model, spec.agent) {
        (Some(m), _) => Some(m.clone()),
        (None, super::Agent::Claude) => Some(claude_model.to_string()),
        (None, _) => None,
    }
}

/// The Job a run record executes as: its prompt (`section`, what the record was created with)
/// wrapped for the cloud, its branch, its merge decision `merge` and its strand step. A reviewed
/// run's first Job holds its merge ([`ReviewMode::Hold`]); a further round of a run (a review's
/// hand off, a reply) is the chain's next link on the same branch and pull request
/// ([`next_link`]), its round's text after the run's prompt ([`round_prompt`]): held
/// ([`ReviewMode::ContinueHold`]) while the run's review has not been handed off, else
/// [`ReviewMode::Answer`]. A run of a repository in `workflow_repos` that merges at green gets
/// [`crate::hostrun::review::WORKFLOW_PARAGRAPH`] and the cloud's host line last. Refused for a
/// `local/` repository.
pub fn record_job(
    rec: &crate::hostrun::RunRecord,
    section: &str,
    merge: MergeDecision,
    default_agent: super::Agent,
    max_timeout_minutes: u64,
    last: Option<&ChainInfo>,
    workflow_repos: &[String],
) -> Result<CloudRun, String> {
    record_job_after(
        rec,
        section,
        merge,
        default_agent,
        max_timeout_minutes,
        last,
        workflow_repos,
        None,
    )
}

/// The Job a run record executes as ([`record_job`]), its reports read from the notes directory
/// `notes`: a round whose author changed starts with nothing of the earlier author's, so it is
/// given what the previous round reported (DJ57, [`crate::hostrun::switched_round_report`]).
#[allow(clippy::too_many_arguments)]
pub fn record_job_in(
    rec: &crate::hostrun::RunRecord,
    section: &str,
    notes: &Path,
    merge: MergeDecision,
    default_agent: super::Agent,
    max_timeout_minutes: u64,
    last: Option<&ChainInfo>,
    workflow_repos: &[String],
) -> Result<CloudRun, String> {
    let report = crate::hostrun::switched_round_report(rec, notes);
    record_job_after(
        rec,
        section,
        merge,
        default_agent,
        max_timeout_minutes,
        last,
        workflow_repos,
        report.as_deref(),
    )
}

/// A land round's Job (DJ76): its agent time limit is at most the budget stamped on the round
/// when it was queued ([`crate::hostrun::land::land_budget`]), the CI waits and merge after it
/// unchanged. Any other round's Job, and a land round queued before the budget, is returned as
/// it is.
pub fn with_land_budget(mut run: CloudRun, rec: &crate::hostrun::RunRecord) -> CloudRun {
    if let Some(minutes) = crate::hostrun::land::land_budget(rec) {
        run.spec.timeout_minutes = run.spec.timeout_minutes.min(minutes.max(1));
    }
    run
}

/// [`record_job`], given what the run's previous round reported (`last_report`): a round whose
/// author is not the previous round's (DJ57) carries it, as a Studio round on a new session does
/// ([`crate::hostrun::author::fresh_round_text`]).
#[allow(clippy::too_many_arguments)]
pub fn record_job_after(
    rec: &crate::hostrun::RunRecord,
    section: &str,
    merge: MergeDecision,
    default_agent: super::Agent,
    max_timeout_minutes: u64,
    last: Option<&ChainInfo>,
    workflow_repos: &[String],
    last_report: Option<&str>,
) -> Result<CloudRun, String> {
    if super::is_local_repo(&rec.repo) {
        return Err(super::LOCAL_ONLY_STUDIO.into());
    }
    if !valid_run_id(&rec.run_id) {
        return Err(format!("{:?} cannot name a run", rec.run_id));
    }
    let part = rec.cloud.clone().unwrap_or_default();
    let slug = record_slug(rec);
    let branch = format!("jesse/{slug}");
    // The Job runs the run's author, as a Studio round does (DJ45): Claude with the run's
    // model, Codex or Kimi with the model their author resolution named (`CODEX_MODEL`,
    // `KIMI_MODEL`), Gemini as the cloud always ran it. A run recorded before 0.239.0 with no
    // launch material keeps its own model.
    let (agent, model, author_model) = if rec.cloud_gemini() {
        (super::Agent::Gemini, rec.model.clone(), None)
    } else {
        match rec.fixed_author() {
            Some(crate::hostrun::author::Author::Claude) => {
                (super::Agent::Claude, rec.model.clone(), None)
            }
            Some(a) => match &rec.author_launch {
                Some(l) => (super::Agent::of_author(a), None, l.model.clone()),
                None => (super::Agent::of_author(a), rec.model.clone(), None),
            },
            None => (default_agent, rec.model.clone(), None),
        }
    };
    let mut spec = DevJobSpec::validate(
        DevJobArgs {
            repo: Some(rec.repo.clone()),
            prompt: Some(section.to_string()),
            model,
            branch_slug: Some(slug),
            test_command: part.test_command.clone(),
            timeout_minutes: part.timeout_minutes,
            ..DevJobArgs::default()
        },
        default_agent,
    )?;
    spec.agent = agent;
    spec.author_model = author_model;
    // A further round of the run (its current round is not its first, nor a capped Job's
    // continuation, which `DevJobs::finalize` makes itself) continues its branch and pull
    // request as the chain's next link. Every Job of a reviewed run before its review is
    // answered holds its merge: the first `hold`, a further one `continue-hold`. The round
    // that carries the review's findings, and every round after it, answers.
    let round = rec.round();
    let further = rec.rounds.len() > 1
        && round.is_some_and(|r| r.auto.as_deref() != Some(crate::hostrun::AUTO_CONTINUATION));
    let held = rec.held_for_review()
        && round.is_none_or(|r| r.auto.as_deref() != Some(crate::hostrun::review::AUTO_REVIEW));
    let review = match (further, held) {
        (true, true) => Some(ReviewMode::ContinueHold),
        (true, false) => Some(ReviewMode::Answer),
        (false, _) if !rec.reviewer_ids().is_empty() => Some(ReviewMode::Hold),
        (false, _) => None,
    };
    let prompt = match round.and_then(|r| r.text.as_deref()).filter(|_| further) {
        Some(text) => match last_report.filter(|r| !r.trim().is_empty()) {
            Some(report) => round_prompt_after(section, report, text),
            None => round_prompt(section, text),
        },
        None => section.to_string(),
    };
    // A held Job itself never merges, whatever the run's decision (`AUTO_MERGE` is cleared);
    // its Job keeps that decision (the merge annotation) for its continuation and its answer,
    // and its prompt says which round merges.
    let holds = matches!(review, Some(ReviewMode::Hold | ReviewMode::ContinueHold));
    // What the round was told of its repository's red `main` when a slot took it (DJ77).
    let prompt = match round.and_then(|r| r.main_red_note.as_deref()) {
        Some(note) => crate::hostrun::runner::with_main_red_note(&prompt, note),
        None => prompt,
    };
    spec.prompt = cloud_prompt(&prompt, &rec.run_id, &rec.repo, &branch, &merge, holds);
    // The standing review and merge paragraph, for a listed repository that merges itself:
    // every Job of the run carries it once.
    if merge == MergeDecision::AtGreen
        && crate::hostrun::review::in_workflow(&rec.repo, workflow_repos)
    {
        if let Some(w) =
            crate::hostrun::review::workflow_text(section, crate::hostrun::review::WHO_MERGES_CLOUD)
        {
            spec.prompt = format!("{}\n\n{w}\n", spec.prompt.trim_end());
        }
    }
    let chain = further.then(|| next_link(rec, last));
    // The cluster's cap, applied by `validate`, does not apply in the cloud: its own does.
    spec.timeout_minutes = cloud_capped_timeout_minutes(part.timeout_minutes, max_timeout_minutes);
    let strand = match (&rec.strand, &rec.item_id, &rec.prompt_path) {
        (Some(note), Some(id), Some(prompt)) => Some(StrandRef {
            note: note.clone(),
            id: id.clone(),
            prompt: prompt.clone(),
        }),
        _ => None,
    };
    let run_id = chain
        .as_ref()
        .map(|c| link_run_id(&c.root, c.link))
        .unwrap_or_else(|| rec.run_id.clone());
    Ok(CloudRun {
        spec,
        run_id,
        merge,
        strand,
        timeout_note: None,
        chain,
        review,
        image: None,
    })
}

/// The branch slug of a cloud run: the Studio's branch name for the same run, cut to the
/// longest slug.
pub fn cloud_slug(run_id: &str, item_text: Option<&str>) -> String {
    let b = crate::hostrun::branch_name(run_id, item_text);
    let cut: String = b.chars().take(super::MAX_SLUG_CHARS).collect();
    cut.trim_end_matches('-').to_string()
}

/// Whether a cloud run asked to merge: its start's `merge`, else its draft's `devjob-merge`.
pub fn asked_merge(notes: &Path, rec: &crate::hostrun::RunRecord) -> bool {
    if let Some(m) = rec.cloud.as_ref().and_then(|c| c.merge) {
        return m;
    }
    rec.prompt_path
        .as_deref()
        .and_then(|p| std::fs::read_to_string(notes.join(p)).ok())
        .is_some_and(|src| draft_merge(&src))
}

/// The branch slug of a run on the cloud: its record's `jesse/<slug>` when it was asked for
/// the cloud, else (an `any` run the Studio named) the cloud's slug for its id and line.
pub fn record_slug(rec: &crate::hostrun::RunRecord) -> String {
    match rec.branch.strip_prefix("jesse/") {
        Some(slug) if !slug.is_empty() => slug.to_string(),
        _ => cloud_slug(&rec.run_id, rec.item_text.as_deref()),
    }
}

/// The outcome a Job the usage limit refused is marked with: its run is held, not reported.
pub const OUTCOME_HELD: &str = "held";
/// The outcome a Job is marked with whose overflow agent's credential failed before the agent
/// ran (DJ45): its run went back to the queue, not reported.
pub const OUTCOME_CREDENTIAL: &str = "credential";
/// The report key the dev agent's entrypoint names a credential failure with (DJ45):
/// `failure_kind: credential`, beside `agent: codex` or `agent: kimi`.
pub const FAILURE_KIND_KEY: &str = "failure_kind";
pub const FAILURE_KIND_CREDENTIAL: &str = "credential";

/// Whether a cloud Job's agent failed on its credential, and which author it was (DJ45): the
/// report failed and says `failure_kind: credential`, and its `agent:` is Codex or Kimi. Read
/// from those two fields alone, never from prose. A Claude or Gemini credential failure is not
/// matched: neither is an overflow agent, so the run ends as its report says.
pub fn credential_refusal(report: &super::DevJobReport) -> Option<crate::hostrun::author::Author> {
    if report.ok() {
        return None;
    }
    let kind = report.extra.get(FAILURE_KIND_KEY)?;
    if kind.trim() != FAILURE_KIND_CREDENTIAL {
        return None;
    }
    match crate::hostrun::author::Author::parse(report.agent.as_deref()?) {
        Ok(a) if a != crate::hostrun::author::Author::Claude => Some(a),
        _ => None,
    }
}
/// The pod log's line that opens the agent's own part (`docker/dev-agent`'s entrypoint).
pub const AGENT_SECTION: &str = "==> agent";

/// Whether a pod's log shows its agent started ([`AGENT_SECTION`]).
pub fn agent_started(log: &str) -> bool {
    log.lines().any(|l| l.trim_end() == AGENT_SECTION)
}

/// The openings of the lines the dev agent's entrypoint writes into the agent's own part of
/// the pod log (`github: hidden from the agent`, `steer: messages from …`), which the report's
/// `agent_final_message` can carry ahead of the agent's last words. Exactly as the entrypoint
/// spells them, case and all, so an agent's own heading such as `Version: …` is not one.
pub const ENTRYPOINT_LINE_OPENINGS: [&str; 6] = [
    "github: hidden from the agent",
    "steer: messages from ",
    "checkpoint: ",
    "agent turn limit: ",
    "SIGTERM: ",
    "agent time: ",
];

/// Whether `line` is one of the entrypoint's own ([`ENTRYPOINT_LINE_OPENINGS`], or its
/// `version: <n> (Claude Code)` line), not the agent's.
pub fn entrypoint_line(line: &str) -> bool {
    let line = line.trim_start();
    ENTRYPOINT_LINE_OPENINGS.iter().any(|p| line.starts_with(p))
        || line
            .strip_prefix("version: ")
            .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()) && v.ends_with(')'))
}

/// Whether a cloud run's agent was refused by its Claude account's own usage limit (a session,
/// weekly, per model or spend limit), and the reset its words name (DJ42). Read from the run's
/// report: it failed, its agent is Claude (`agent: claude`), the agent itself exited non zero
/// (`agent exited <n>`), the Job did not hit its own deadline, and the agent's last message
/// opens with the CLI's refusal: its first line starts `You've hit your` and names a `limit`
/// (`You've hit your individual spend limit · … · your weekly limit resets Dec 3, 9am (UTC)`).
/// The entrypoint's own lines ahead of it ([`entrypoint_line`]) are passed over: on 2026-11-30
/// every refused run's message opened with `github: hidden from the agent`, and reading that as
/// the first line failed three runs the hold was meant to keep (DJ43).
/// Text that only quotes those words later in a message, any other agent and any other failure
/// are not matched. A run that already has a pull request (a further round on it) is matched
/// as any other. The reset is [`crate::hostrun::stream::reset_in_text`]'s reading of that
/// first line; `None` in it when the line names none.
pub fn limit_refusal(
    report: &super::DevJobReport,
    failure_reason: Option<&str>,
    now_ms: u64,
) -> Option<crate::hostrun::stream::UsageLimit> {
    if report.ok() || failure_reason.is_some_and(|r| r.starts_with("DeadlineExceeded")) {
        return None;
    }
    let claude = report
        .agent
        .as_deref()
        .is_some_and(|a| a.trim().eq_ignore_ascii_case("claude"));
    if !claude {
        return None;
    }
    let exited = report
        .agent_exit
        .as_deref()
        .and_then(|e| e.trim().parse::<i64>().ok())
        .is_some_and(|code| code != 0)
        || report
            .failure
            .as_deref()
            .is_some_and(|f| f.contains("agent exited"));
    if !exited {
        return None;
    }
    let first = report
        .agent_final_message
        .as_deref()?
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !entrypoint_line(l))?;
    let lower = first.to_ascii_lowercase().replace('\u{2019}', "'");
    let refused = ["you've hit your", "you have hit your"]
        .iter()
        .any(|p| lower.starts_with(p))
        && lower.contains("limit");
    refused.then(|| crate::hostrun::stream::UsageLimit {
        resets_at_ms: crate::hostrun::stream::reset_in_text(first, now_ms),
    })
}

/// The Job that continues the capped link `link_run_id` (its `jesse.dev/continuation-of`), the
/// newest when a retried pass made two. `None` when the link did not continue.
pub fn continuation_job(
    jobs: &[(k8s_openapi::api::batch::v1::Job, JobView)],
    link_run_id: &str,
) -> Option<String> {
    jobs.iter()
        .filter(|(j, _)| {
            j.metadata
                .annotations
                .as_ref()
                .and_then(|a| a.get(ANN_CONTINUATION_OF))
                .is_some_and(|of| of == link_run_id)
        })
        .max_by_key(|(_, v)| v.created_ms)
        .map(|(_, v)| v.name.clone())
}

/// How far a Job's creation time may read before the moment its run was taken, Kubernetes'
/// clock and this Mac's being two clocks with whole second stamps.
pub const ADOPT_SKEW_MS: u64 = 60_000;

/// The Job a run taken but never named ([`crate::hostrun::HostRuns::unnamed_on_cloud`]) was
/// made as before the bridge stopped: one carrying its run id (for a further round, the next
/// link's, [`next_link`]), created no earlier than it was taken, owned by no other run. `None`:
/// no Job was made, so it is queued again.
pub fn adopted_job<'a>(
    views: &'a [JobView],
    rec: &crate::hostrun::RunRecord,
) -> Option<&'a JobView> {
    let taken = rec
        .cloud
        .as_ref()
        .and_then(|c| c.taken_at.as_deref())
        .and_then(crate::hostrun::ms_of)?;
    let ran = rec.cloud.as_ref().map(|c| c.jobs.len() as u32).unwrap_or(0);
    let id = link_run_id(&rec.run_id, ran);
    // A Job already reported, or one the usage limit refused, ended an earlier attempt of the
    // same link: it is never this attempt's.
    let refused = rec
        .cloud
        .as_ref()
        .map(|c| c.limit_refused.as_slice())
        .unwrap_or_default();
    views
        .iter()
        .filter(|v| v.run_id.as_deref() == Some(id.as_str()))
        .filter(|v| !v.reported && !refused.contains(&v.name))
        .filter(|v| v.created_ms + ADOPT_SKEW_MS >= taken)
        .max_by_key(|v| v.created_ms)
}

/// The Jobs a pass may count and release while the cloud's usage limit hold is on (`probes`,
/// [`crate::hostrun::HostRuns::cloud_hold_probes`]): every Job but a suspended one that is not
/// the hold's probe. A Job made before the refusal and still waiting for a worker would meet
/// the same limit, so it stays suspended, and holds no slot the probe needs, until the hold
/// lifts. With the hold off (`None`), every Job.
pub fn held_back(
    views: Vec<super::JobView>,
    probes: Option<&HashSet<String>>,
) -> Vec<super::JobView> {
    match probes {
        None => views,
        Some(p) => views
            .into_iter()
            .filter(|v| !v.is_queued() || p.contains(&v.name))
            .collect(),
    }
}

impl DevJobs {
    fn runtime(&self) -> Result<&CloudRuntime, String> {
        self.rt
            .as_ref()
            .ok_or_else(|| "this is not the cloud host's server".to_string())
    }

    fn notes(&self) -> Result<PathBuf, String> {
        self.sink
            .get()
            .map(|s| s.notes_root.clone())
            .ok_or_else(|| "the bridge is still starting: no vault is attached yet".to_string())
    }

    /// `devjob_start` with `host: "cloud"`: a run record in the Studio's queue, through the
    /// Studio's own start ([`crate::hostrun::HostRuns::start_on`]), which a cloud slot takes in
    /// queue order ([`DevJobs::drain_studio`]).
    pub async fn start_cloud(
        &self,
        studio: &Arc<crate::hostrun::HostRuns>,
        req: CloudStart,
        origin: &str,
    ) -> Result<Value, String> {
        let rt = self.runtime()?;
        // `cloud:<pool>`: a pool this bridge has, else refused with the ones it has.
        if let Some(p) = &req.pool {
            let infos = self.pool_infos();
            let names: Vec<String> = infos.iter().map(|i| i.name.clone()).collect();
            if !names.contains(p) {
                return Err(format!(
                    "host \"cloud:{p}\": this bridge has no cloud pool {p:?}; its pools are {}",
                    names.join(", ")
                ));
            }
            // A start is always a run's first Job, which a reserved pool never takes (DJ74).
            if infos.iter().any(|i| &i.name == p && i.land_rounds_only) {
                return Err(format!(
                    "host \"cloud:{p}\": pool {p} is land_rounds_only, reserved for the rounds \
                     that finish work on an open pull request; a new run may not be pinned to \
                     it. Use cloud, or pin another pool."
                ));
            }
        }
        let kind = match req.kind {
            CloudKind::Item {
                strand,
                item_id,
                repo,
            } => crate::hostrun::StartKind::Item {
                strand,
                item_id,
                repo,
                scheduled: false,
            },
            CloudKind::Draft { draft, repo } => crate::hostrun::StartKind::Draft {
                draft,
                repo,
                item: req.item.clone(),
            },
            CloudKind::Free(spec) => crate::hostrun::StartKind::Free {
                repo: spec.repo,
                prompt: spec.prompt,
                slug: spec.branch_slug,
                model: spec.model,
                item: req.item.clone(),
            },
        };
        let part = crate::hostrun::CloudPart {
            merge: req.merge,
            agent: req.agent,
            test_command: req.test_command,
            timeout_minutes: req.timeout_minutes,
            pinned_pool: req.pool.clone(),
            ..crate::hostrun::CloudPart::default()
        };
        // A new run takes no id a cloud Job already carries, in any pool.
        let mut ids = HashSet::new();
        let mut listed = true;
        for srv in self.pool_servers() {
            match srv.views().await {
                Ok(views) => ids.extend(views.into_iter().filter_map(|(_, v)| v.run_id)),
                Err(_) => listed = false,
            }
        }
        if listed {
            studio.set_cloud_ids(ids);
        }
        let started = studio
            .start_on(
                crate::hostrun::StartRequest {
                    kind,
                    origin: origin.to_string(),
                    again: false,
                    reviewer: req.reviewer,
                    review_focus: req.review_focus,
                    priority: req.priority,
                    merge: None,
                },
                Some(part),
            )
            .await
            .map_err(|e| e.message().to_string())?;
        self.wake();
        let rec = studio
            .get(&started.run_id)
            .ok_or_else(|| format!("{} was created but cannot be read", started.run_id))?;
        let notes = studio.notes_root().to_path_buf();
        let merge = merge_decision(
            &rec.repo,
            asked_merge(&notes, &rec),
            &rt.settings.merge_deny,
        );
        let granted = cloud_capped_timeout_minutes(
            req.timeout_minutes,
            rt.settings.effective_max_timeout_minutes(),
        );
        let mut out = json!({
            "run_id": rec.run_id,
            "host": "cloud",
            "status": rec.status,
            "waiting_for": rec.waiting_for,
            "priority": rec.priority,
            "branch": rec.branch,
            "merge": merge.annotation(),
            "timeout_minutes": granted,
            "timeout_note": super::timeout_reduced_note(req.timeout_minutes, granted, "the cloud"),
            "agent": crate::hostrun::served_agent(&rec),
        });
        if let Some(p) = &req.pool {
            out["pool"] = json!(format!("cloud:{p}"));
        }
        Ok(out)
    }

    /// The Job a run record executes as ([`record_job`]), with this bridge's merge deny list,
    /// default agent and time cap. Refused for a `local/` repository.
    pub fn record_run(
        &self,
        rt: &CloudRuntime,
        notes: &Path,
        rec: &crate::hostrun::RunRecord,
        section: &str,
        last: Option<&ChainInfo>,
    ) -> Result<CloudRun, String> {
        let merge = merge_decision(&rec.repo, asked_merge(notes, rec), &rt.settings.merge_deny);
        let workflow = self
            .studio
            .get()
            .map(|s| s.workflow_repos())
            .unwrap_or_default();
        record_job_in(
            rec,
            section,
            notes,
            merge,
            self.default_agent,
            rt.settings.effective_max_timeout_minutes(),
            last,
            &workflow,
        )
        .map(|run| with_land_budget(run, rec))
    }

    /// Create a resolved cloud run's ConfigMap and Job, suspended until a worker is idle.
    pub async fn create_cloud_run(&self, run: &CloudRun, origin: &str) -> Result<Started, String> {
        let rt = self.runtime()?;
        let extras = job_extras(
            &rt.settings,
            &run.run_id,
            run.merge.clone(),
            run.chain.clone(),
            run.review,
        );
        let image = rt.resolve_image(run.image.as_deref(), &self.settings.image)?;
        self.create_run(
            &run.spec,
            origin,
            run.strand.as_ref(),
            Some((&extras, image.as_str())),
        )
        .await
    }

    /// The labelled Job whose name, or whose run id, is `key`, in any pool.
    pub async fn find_cloud_job(&self, key: &str) -> Result<Option<JobView>, String> {
        Ok(self.find_cloud_job_at(key).await?.map(|(_, v)| v))
    }

    /// `devjob_status` of a cloud Job asked for by its name or run id: the Job as it runs,
    /// `host` `cloud`, its run id and its pool (`cloud:<pool>`), as a run record's status says
    /// it. `None` when no pool has it.
    pub async fn cloud_job_status(&self, key: &str) -> Result<Option<Value>, String> {
        let Some((srv, v)) = self.find_cloud_job_at(key).await? else {
            return Ok(None);
        };
        let Some(r) = srv.run_here(&v.name).await? else {
            return Ok(None);
        };
        let mut out = json!(r);
        out["host"] = json!("cloud");
        out["run_id"] = json!(v.run_id);
        if let Some(p) = srv.pool_name() {
            out["pool"] = json!(format!("cloud:{p}"));
        }
        if let Some(rt) = srv.rt.as_ref() {
            out["image_channel"] = rt.image_json(&srv.settings.image);
        }
        Ok(Some(out))
    }

    /// [`DevJobs::find_cloud_job`], with the server of the pool whose namespace has it.
    pub async fn find_cloud_job_at(
        &self,
        key: &str,
    ) -> Result<Option<(&DevJobs, JobView)>, String> {
        let mut hits: Vec<(&DevJobs, JobView)> = Vec::new();
        for srv in self.pool_servers() {
            let views = srv.views().await?;
            hits.extend(
                views
                    .into_iter()
                    .map(|(_, v)| v)
                    .filter(|v| v.name == key || v.run_id.as_deref() == Some(key))
                    .map(|v| (srv, v)),
            );
        }
        hits.sort_by_key(|(_, v)| std::cmp::Reverse(v.created_ms));
        Ok(hits.into_iter().next())
    }

    /// `devjob_cancel` of a cloud Job no run record owns (one an earlier bridge created): a
    /// queued Job and its ConfigMap are deleted (nothing ran, nothing is reported); a released one
    /// is marked cancelled and ended through its deadline, and the watcher reports it from what
    /// it has.
    pub async fn cancel_cloud(&self, key: &str) -> Result<Value, String> {
        let (v, how) = self.stop_job(key).await?;
        Ok(match how {
            crate::hostrun::CloudCancel::Deleted => {
                json!({ "run_id": v.run_id, "job_name": v.name, "host": "cloud", "status": "cancelled", "reported": false })
            }
            crate::hostrun::CloudCancel::Stopping => {
                json!({ "run_id": v.run_id, "job_name": v.name, "host": "cloud", "status": "cancelling", "reported": "when the watcher next passes" })
            }
        })
    }

    /// Stop the Job `key` (its name or run id): delete it while it is suspended, else end it
    /// through its deadline, marked cancelled. What [`DevJobs::cancel_cloud`] and a run record's
    /// own cancel ([`crate::hostrun::CloudJobs`]) both do.
    async fn stop_job(&self, key: &str) -> Result<(JobView, crate::hostrun::CloudCancel), String> {
        let Some((srv, v)) = self.find_cloud_job_at(key).await? else {
            return Err(format!("no cloud run is named {key:?}"));
        };
        srv.stop_found(v).await
    }

    /// [`DevJobs::stop_job`] of the Job `v`, found in this server's own namespace.
    async fn stop_found(
        &self,
        v: JobView,
    ) -> Result<(JobView, crate::hostrun::CloudCancel), String> {
        if v.finished.is_some() {
            return Err(format!("{} has already finished", v.name));
        }
        let _gate = self.gate.lock().await;
        if v.suspended {
            let dp = DeleteParams {
                propagation_policy: Some(PropagationPolicy::Background),
                ..DeleteParams::default()
            };
            self.jobs()
                .delete(&v.name, &dp)
                .await
                .map_err(|e| format!("could not delete the Job {}: {e}", v.name))?;
            if let Some(cm) = &v.config_map {
                let _ = self
                    .config_maps()
                    .delete(cm, &DeleteParams::default())
                    .await;
            }
            eprintln!("jesse-bridge: devjob CANCEL {} (queued, deleted)", v.name);
            self.wake.notify_one();
            return Ok((v, crate::hostrun::CloudCancel::Deleted));
        }
        let patch = json!({
            "metadata": { "annotations": { ANN_CANCELLED: "true" } },
            "spec": { "activeDeadlineSeconds": 1 },
        });
        self.jobs()
            .patch(&v.name, &PatchParams::default(), &Patch::Merge(&patch))
            .await
            .map_err(|e| format!("could not stop the Job {}: {e}", v.name))?;
        eprintln!("jesse-bridge: devjob CANCEL {} (running, stopped)", v.name);
        self.wake.notify_one();
        Ok((v, crate::hostrun::CloudCancel::Stopping))
    }

    /// While a cloud slot is free and a worker can be had, take the first queued run whose host
    /// allows the cloud, in the one queue's order ([`crate::hostrun::HostRuns::take_for_cloud`]),
    /// and make its Job. The run keeps its record; its Job is named on it. A run whose Job
    /// cannot be made now goes back to the queue; one the cloud can never run is refused.
    ///
    /// With several pools (DJ55) each run goes to the pool [`drain_order`] puts first that takes
    /// it: a free slot, not held, under its own cap, the most free slots first, ties in config
    /// order; a held pool takes only its hold's probe. `servers` is every pool's server with its
    /// runtime, `main` first, and `reserves` each pool's reserve, in the same order.
    async fn drain_studio(
        &self,
        servers: &[(&DevJobs, &CloudRuntime)],
        idle_ready: usize,
        reserves: &[Reserve],
    ) {
        let Some(studio) = self.studio.get().cloned() else {
            return;
        };
        let Ok(notes) = self.notes() else {
            return;
        };
        let mut views: Vec<JobView> = Vec::new();
        // The model each Job was given (DJ72), for a run that adopts its Job.
        let mut models: HashMap<String, Option<String>> = HashMap::new();
        for (srv, _) in servers {
            match srv.views().await {
                Ok(all) => views.extend(all.into_iter().map(|(j, v)| {
                    models.insert(v.name.clone(), super::job_model_env(&j));
                    v
                })),
                Err(_) => return,
            }
        }
        studio.set_cloud_ids(views.iter().filter_map(|v| v.run_id.clone()).collect());
        // The cloud's usage limit hold: each queued cloud run says whether it waits for it.
        // While it is on, `take_for_cloud` takes only the hold's one probe, at its reset.
        let s = studio.clone();
        let _ = tokio::task::spawn_blocking(move || s.cloud_hold_pass()).await;
        // Pacing on the cloud's Claude account (DJ43): while it holds, `take_for_cloud` takes
        // only a run Jeremy overrode it for. Not read today, so not paced: the reactive hold
        // above is the cloud's one guard.
        studio.pace_cloud(crate::hostrun::now_ms()).await;
        // A run taken but never named: the bridge stopped in between. Nothing is being taken
        // now (this pass is the only taker), so each is adopted by its Job or queued again.
        let s = studio.clone();
        let unnamed = tokio::task::spawn_blocking(move || s.unnamed_on_cloud())
            .await
            .unwrap_or_default();
        for rec in unnamed {
            let s = studio.clone();
            let id = rec.run_id.clone();
            match adopted_job(&views, &rec) {
                Some(v) => {
                    let (job, branch) = (v.name.clone(), format!("jesse/{}", v.slug));
                    let model = models.get(&job).cloned().flatten();
                    eprintln!("jesse-bridge: devjob cloud: run {id} adopts its Job {job}");
                    let _ = tokio::task::spawn_blocking(move || {
                        s.note_cloud_job(&id, &job, &branch, model.as_deref())
                    })
                    .await;
                }
                None => {
                    let _ = tokio::task::spawn_blocking(move || {
                        s.return_from_cloud(&id, "the bridge stopped before its Job was made")
                    })
                    .await;
                }
            }
        }
        // A pool with no dev-agent image yet (DJ61: the first smoke has not passed) takes no
        // run, and while no pool has one, every queued cloud run says it waits for that smoke.
        let has_image: Vec<bool> = servers
            .iter()
            .map(|(srv, rt)| rt.image_for(&srv.settings.image).is_some())
            .collect();
        if servers.iter().any(|(_, rt)| rt.channel.is_some()) {
            let (s, none) = (studio.clone(), !has_image.iter().any(|h| *h));
            let _ = tokio::task::spawn_blocking(move || s.cloud_image_wait(none)).await;
        }
        let mut no_round: HashSet<usize> = HashSet::new();
        loop {
            let now = crate::hostrun::now_ms();
            let mut loads = Vec::new();
            let mut waiting = 0;
            for (srv, rt) in servers {
                let views: Vec<JobView> = match srv.views().await {
                    Ok(v) => v.into_iter().map(|(_, v)| v).collect(),
                    Err(_) => return,
                };
                let (s, pool) = (studio.clone(), rt.settings.pool.clone());
                let probes = tokio::task::spawn_blocking(move || s.cloud_hold_probes_in(&pool))
                    .await
                    .ok()
                    .flatten();
                let views = held_back(views, probes.as_ref());
                let live = views
                    .iter()
                    .filter(|v| v.is_active() || v.is_queued())
                    .count();
                waiting += views.iter().filter(|v| v.is_queued()).count();
                loads.push((
                    rt.settings.max_concurrent.saturating_sub(live),
                    probes.is_some(),
                ));
            }
            // An idle worker not already promised to a queued cloud run, or room for one more.
            // With several pools, an idle worker is room only for a pool whose cap still lets
            // it resume a Job: a pool past its cap would hold the run in its namespace while
            // another pool could run it.
            let idle_left = idle_ready.saturating_sub(waiting) > 0;
            let several = servers.len() > 1;
            let loads: Vec<PoolLoad> = loads
                .into_iter()
                .zip(servers.iter().zip(reserves))
                .zip(&has_image)
                .map(|(((free, held), ((_, rt), reserve)), &image)| PoolLoad {
                    free,
                    held,
                    reserved: rt.settings.land_rounds_only,
                    under_cap: image
                        && free > 0
                        && ((idle_left && (!several || rt.can_resume(reserve)))
                            || rt.can_add_worker(reserve)),
                })
                .collect();
            let mut taken = None;
            for i in drain_order(&loads) {
                // A reserved pool that found no round this pass finds none later in it.
                if no_round.contains(&i) {
                    continue;
                }
                let (s, n, pool) = (
                    studio.clone(),
                    notes.clone(),
                    servers[i].1.settings.pool.clone(),
                );
                let got = tokio::task::spawn_blocking(move || s.take_for_cloud_in(&n, now, &pool))
                    .await
                    .ok()
                    .flatten();
                if let Some(rec) = got {
                    taken = Some((i, rec));
                    break;
                }
                if loads[i].reserved {
                    no_round.insert(i);
                }
            }
            let Some((i, rec)) = taken else {
                return;
            };
            let (srv, rt) = servers[i];
            let id = rec.run_id.clone();
            // A further round's chain goes on from the run's last Job, while kc1 keeps it, in
            // whichever pool's namespace it ran.
            let last = match rec.cloud.as_ref().and_then(|c| c.jobs.last()) {
                Some(name) => {
                    let prev = link_run_id(
                        &id,
                        rec.cloud.as_ref().map_or(1, |c| c.jobs.len() as u32) - 1,
                    );
                    let mut found = None;
                    for (s, _) in servers {
                        if let Ok(Some(j)) = s.jobs().get_opt(name).await {
                            found = Some(ChainInfo::of(&j, &prev));
                            break;
                        }
                    }
                    found
                }
                None => None,
            };
            let run = studio
                .section_of(&id)
                .and_then(|section| srv.record_run(rt, &notes, &rec, &section, last.as_ref()));
            let run = match run {
                Ok(run) => run,
                Err(e) => {
                    let s = studio.clone();
                    let (i, why) = (id.clone(), e.clone());
                    let _ = tokio::task::spawn_blocking(move || s.refused_by_cloud(&i, &why)).await;
                    continue;
                }
            };
            match srv.make_record_job(&run, &id, &rec.origin).await {
                Ok(started) => {
                    let s = studio.clone();
                    let job = started.job_name.clone();
                    let branch = format!("jesse/{}", started.branch_slug);
                    let i = id.clone();
                    // With the model its Job was given (DJ72), in the same write.
                    let model = cloud_job_model(&run.spec, &rt.settings.model);
                    let after = tokio::task::spawn_blocking(move || {
                        s.note_cloud_job(&i, &job, &branch, model.as_deref())
                    })
                    .await;
                    // The image its Job runs (DJ61), for devjob_status.
                    if let Some(image) = started.image.clone() {
                        let (s, i, j) = (studio.clone(), id.clone(), started.job_name.clone());
                        let _ =
                            tokio::task::spawn_blocking(move || s.note_job_image(&i, &j, &image))
                                .await;
                    }
                    if servers.len() > 1 {
                        eprintln!(
                            "jesse-bridge: devjob cloud took run {id} as {} on pool {}",
                            started.job_name, rt.settings.pool
                        );
                    } else {
                        eprintln!(
                            "jesse-bridge: devjob cloud took run {id} as {}",
                            started.job_name
                        );
                    }
                    // A run its slot fixed on Codex or Kimi says so, as a Studio run does.
                    studio.cloud_job_started(&id).await;
                    // Cancelled while its Job was being made: stop the Job it now has.
                    let cancelled = after.ok().flatten().is_some_and(|r| {
                        r.round().is_some_and(|x| x.cancel_requested_at.is_some())
                    });
                    if cancelled {
                        match srv.stop_job(&started.job_name).await {
                            Ok((_, crate::hostrun::CloudCancel::Deleted)) => {
                                let s = studio.clone();
                                let end = crate::hostrun::CloudEnd {
                                    job: started.job_name.clone(),
                                    status: crate::hostrun::RunStatus::Cancelled,
                                    report_path: None,
                                    continued_as: None,
                                    error: None,
                                    leaks: Vec::new(),
                                    no_work: false,
                                    pull_request: None,
                                    wants_normal_round: None,
                                    handoff_checkpoint: None,
                                    blocked_main_red: None,
                                };
                                let _ =
                                    tokio::task::spawn_blocking(move || s.cloud_ended(&end)).await;
                            }
                            Ok(_) => {}
                            Err(e) => eprintln!("jesse-bridge: devjob cloud {id}: {e}"),
                        }
                    }
                }
                Err(e) => {
                    let s = studio.clone();
                    let _ = tokio::task::spawn_blocking(move || s.return_from_cloud(&id, &e)).await;
                    return;
                }
            }
        }
    }

    /// The dev job workers, as a pass sees them: the nodes in the pool, whether a dev job pod of
    /// any cloud pool is on each, how long each has been idle, and its expiry from kc-burst.
    /// Also returns the instant the expiries were worked out at, so an extension later in the
    /// pass counts only the time since, how many released Jobs of each pool wait for a worker,
    /// and which pool's Job holds each busy worker. Every pool's pods and Jobs are read, so a
    /// worker another pool's Job holds is never seen idle; any of them that cannot be read
    /// fails the whole pass, as `main`'s own always did.
    async fn pool(&self, servers: &[(&DevJobs, &CloudRuntime)]) -> Result<PoolView, String> {
        let rt = servers[0].1;
        let nodes: Api<Node> = Api::all(self.client.clone());
        let list = nodes
            .list(&ListParams::default().labels(&format!("{POOL_LABEL}={POOL_VALUE}")))
            .await
            .map_err(|e| format!("could not list the dev job workers: {e}"))?;
        let node_names: HashSet<String> = list
            .items
            .iter()
            .filter_map(|n| n.metadata.name.clone())
            .collect();
        let live = |p: &&Pod| pod_live(p);
        let mut busy = HashSet::new();
        let mut owner: HashMap<String, usize> = HashMap::new();
        let mut unplaced = Vec::new();
        let mut read: Vec<PoolRead> = Vec::new();
        for (i, (srv, srt)) in servers.iter().enumerate() {
            let pods: Api<Pod> = Api::namespaced(srv.client.clone(), &srv.settings.namespace);
            let pods = pods.list(&ListParams::default()).await.map_err(|e| {
                if servers.len() > 1 {
                    format!(
                        "could not list the dev job pods of pool {}: {e}",
                        srt.settings.pool
                    )
                } else {
                    format!("could not list the dev job pods: {e}")
                }
            })?;
            let jobs = srv.views().await?;
            let mine = busy_workers(&pods.items, &jobs);
            for w in &mine {
                owner.entry(w.clone()).or_insert(i);
            }
            busy.extend(mine);
            srv.end_lost(srt, &jobs, &pods.items, &node_names).await;
            // Released Jobs whose pod is not on a node yet: each will take an idle worker.
            let placed_jobs: HashSet<String> = pods
                .items
                .iter()
                .filter(live)
                .filter(|p| p.spec.as_ref().and_then(|s| s.node_name.as_ref()).is_some())
                .filter_map(|p| {
                    p.metadata
                        .labels
                        .as_ref()
                        .and_then(|l| l.get(super::POD_JOB_LABEL).cloned())
                })
                .collect();
            // A pinned Job already holds its own worker (busy above), so it takes no other.
            unplaced.push(
                jobs.iter()
                    .filter(|(j, v)| {
                        v.is_active()
                            && !placed_jobs.contains(&v.name)
                            && pinned_worker(j).is_none()
                    })
                    .count(),
            );
            read.push((jobs, pods.items));
        }
        // Expiries matter for a busy worker (to extend it) and an age for an idle ready one (to
        // place a Job onto it), so kc-burst (a provider API call) is asked only while there is a
        // worker at all.
        let (expiries, ages): (HashMap<String, Option<u64>>, HashMap<String, Option<u64>>) =
            if list.items.is_empty() {
                (HashMap::new(), HashMap::new())
            } else {
                match rt.burst.status().await {
                    Ok(ws) => (
                        ws.iter().map(|w| (w.name.clone(), w.expires)).collect(),
                        ws.into_iter().map(|w| (w.name, w.age_seconds)).collect(),
                    ),
                    Err(e) => {
                        eprintln!("jesse-bridge: devjob cloud: {e}");
                        (HashMap::new(), HashMap::new())
                    }
                }
            };
        let now_ms = crate::system_time_to_ms(std::time::SystemTime::now());
        let at = tokio::time::Instant::now();
        let now = now_ms / 1000;
        let mut left = HashMap::new();
        for (i, (jobs, pods)) in read.iter().enumerate() {
            for (w, l) in job_time_left(jobs, pods, now_ms) {
                owner.entry(w.clone()).or_insert(i);
                left.entry(w).or_insert(l);
            }
        }
        let seen: Vec<(String, bool)> = list
            .items
            .iter()
            .filter_map(|n| n.metadata.name.clone())
            .map(|n| {
                let b = busy.contains(&n);
                (n, b)
            })
            .collect();
        let idle = lock(&rt.idle).observe(&seen);
        let workers = list
            .items
            .iter()
            .filter_map(|n| {
                let name = n.metadata.name.clone()?;
                let run = n.metadata.labels.as_ref()?.get(RUN_LABEL)?.clone();
                let ready = n
                    .status
                    .as_ref()
                    .and_then(|s| s.conditions.as_ref())
                    .is_some_and(|cs| cs.iter().any(|c| c.type_ == "Ready" && c.status == "True"));
                let unschedulable = n
                    .spec
                    .as_ref()
                    .and_then(|s| s.unschedulable)
                    .unwrap_or(false);
                Some(PoolWorker {
                    busy: busy.contains(&name),
                    idle_for: idle.get(&name).copied().unwrap_or_default(),
                    expires_in: expiries
                        .get(&name)
                        .copied()
                        .flatten()
                        .map(|e| Duration::from_secs(e.saturating_sub(now))),
                    age: ages.get(&name).copied().flatten().map(Duration::from_secs),
                    job_left: left.get(&name).copied(),
                    ready: ready && !unschedulable,
                    name,
                    run,
                })
            })
            .collect();
        Ok(PoolView {
            workers,
            unplaced,
            at,
            owner,
        })
    }

    /// End every released Job whose pinned worker has been gone [`LOST_WORKER_GRACE`]
    /// ([`lost_worker_jobs`]): marked [`ANN_LOST_WORKER`] and stopped through its deadline, as a
    /// cancel is, so it is reported failed now, with the reason, not hours later with none.
    async fn end_lost(
        &self,
        rt: &CloudRuntime,
        jobs: &[(Job, JobView)],
        pods: &[Pod],
        nodes: &HashSet<String>,
    ) {
        let lost = lost_worker_jobs(jobs, pods, nodes);
        let now = tokio::time::Instant::now();
        let due: Vec<(String, String)> = {
            let mut since = lock(&rt.lost_since);
            since.retain(|k, _| lost.iter().any(|(n, _)| n == k));
            lost.into_iter()
                .filter(|(n, _)| {
                    now.saturating_duration_since(*since.entry(n.clone()).or_insert(now))
                        >= LOST_WORKER_GRACE
                })
                .collect()
        };
        for (name, worker) in due {
            let patch = json!({
                "metadata": { "annotations": { ANN_LOST_WORKER: worker } },
                "spec": { "activeDeadlineSeconds": 1 },
            });
            match self
                .jobs()
                .patch(&name, &PatchParams::default(), &Patch::Merge(&patch))
                .await
            {
                Ok(_) => {
                    lock(&rt.lost_since).remove(&name);
                    eprintln!(
                        "jesse-bridge: devjob LOST {name}: its worker {worker} is gone; ended"
                    );
                    self.wake.notify_one();
                }
                Err(e) => eprintln!("jesse-bridge: devjob {name}: could not end it: {e}"),
            }
        }
    }

    /// Every pool's server with its runtime, `main` (this one, with `rt`) first.
    fn pool_runtimes<'a>(&'a self, rt: &'a CloudRuntime) -> Vec<(&'a DevJobs, &'a CloudRuntime)> {
        std::iter::once((self, rt))
            .chain(
                self.peers
                    .get()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p.rt.as_ref().map(|r| (p.as_ref(), r))),
            )
            .collect()
    }

    /// One cloud pass, after the reports: take what the Studio's queue offers, plan the workers,
    /// and release queued Jobs onto idle ones. On pool `main`'s server, for every pool: the
    /// workers are shared, each pool's slots, hold and cost cap its own.
    pub(super) async fn cloud_pass(&self, rt: &CloudRuntime) {
        let servers = self.pool_runtimes(rt);
        // A `land_rounds_only` trial starts at the first pass that sees the key (DJ74).
        let now = crate::hostrun::now_ms();
        for (_, r) in &servers {
            r.land_rounds_since(now);
        }
        self.image_pass(&servers).await;
        let view = match self.pool(&servers).await {
            Ok(p) => p,
            Err(e) => {
                eprintln!("jesse-bridge: devjob cloud: {e}");
                return;
            }
        };
        let idle_ready = view.workers.iter().filter(|w| w.ready && !w.busy).count();
        let reserves: Vec<Reserve> = servers
            .iter()
            .enumerate()
            .map(|(i, (_, r))| r.reserve_of(&view.owned_by(i), r.fresh_worker_secs()))
            .collect();
        self.drain_studio(&servers, idle_ready, &reserves).await;
        let _gate = self.gate.lock().await;
        let view = match self.pool(&servers).await {
            Ok(p) => p,
            Err(e) => {
                eprintln!("jesse-bridge: devjob cloud: {e}");
                return;
            }
        };
        let mut views_by: Vec<Vec<JobView>> = Vec::new();
        for (srv, srt) in &servers {
            let views: Vec<JobView> = match srv.views().await {
                Ok(v) => v.into_iter().map(|(_, v)| v).collect(),
                Err(e) => {
                    eprintln!("jesse-bridge: devjob cloud: {e}");
                    return;
                }
            };
            // While a pool's usage limit hold is on, only its probe's Job is released or asks
            // for a worker.
            let probes = match self.studio.get().cloned() {
                Some(s) => {
                    let pool = srt.settings.pool.clone();
                    tokio::task::spawn_blocking(move || s.cloud_hold_probes_in(&pool))
                        .await
                        .ok()
                        .flatten()
                }
                None => None,
            };
            views_by.push(held_back(views, probes.as_ref()));
        }
        let demand: usize = views_by
            .iter()
            .flatten()
            .filter(|v| v.is_active() || v.is_queued())
            .count();
        let idle_ready: Vec<PoolWorker> = view
            .workers
            .iter()
            .filter(|w| w.ready && !w.busy)
            .cloned()
            .collect();
        // The reserve of every run already going, fresh from this pass: a run that ended frees
        // its own at once. Each pool's own: its Jobs' workers, its own starting workers.
        // An `up` is for a queued Job: its worst case, and a still starting worker's, is a fresh
        // worker's to the longest queued deadline. A worker a Job is resumed onto is idle, so
        // no pool's: the reserve is the same before and after the resumes are matched.
        let owned: Vec<Vec<PoolWorker>> = (0..servers.len())
            .map(|i| {
                view.workers
                    .iter()
                    .filter(|w| view.owner.get(&w.name) == Some(&i))
                    .cloned()
                    .collect()
            })
            .collect();
        let up_secs: Vec<u64> = servers
            .iter()
            .zip(&views_by)
            .map(|((_, r), v)| r.queued_worker_secs(v))
            .collect();
        let mut reserve: Vec<Reserve> = servers
            .iter()
            .enumerate()
            .map(|(i, (_, r))| r.reserve_of(&owned[i], up_secs[i]))
            .collect();
        // What resuming Job `name` of pool `i` onto `worker` may add in extensions.
        let resume_secs = |i: usize, name: &str, worker: &str| {
            let deadline = views_by[i]
                .iter()
                .find(|v| v.name == name)
                .and_then(|v| v.active_deadline_secs)
                .unwrap_or(0)
                .max(0) as u64;
            extension_secs(
                view.workers
                    .iter()
                    .find(|w| w.name == worker)
                    .and_then(|w| w.expires_in),
                Duration::from_secs(deadline),
            )
        };
        // Each pool in turn matches its queued Jobs to the idle workers no released Job and no
        // earlier pool took ([`cloud_resumable`]). With several pools, a resume the pool's cap
        // refuses leaves its worker to the pools after it, so a pool past its cap never keeps
        // an idle worker from one that may use it.
        let several = servers.len() > 1;
        let mut resume_blocked: Vec<Option<String>> = vec![None; servers.len()];
        let mut refused_on: Vec<(String, String)> = Vec::new();
        let unplaced: usize = view.unplaced.iter().sum();
        let mut free: Vec<PoolWorker> = idle_ready.into_iter().skip(unplaced).collect();
        let mut resumes: Vec<Vec<(String, String)>> = Vec::new();
        let mut short = false;
        for (i, ((_, srt), views)) in servers.iter().zip(&views_by).enumerate() {
            let p = cloud_resumable(
                views,
                srt.settings.max_concurrent,
                &free,
                0,
                rt.settings.effective_worker_life_minutes(),
            );
            short |= !p.spent.is_empty();
            let mut mine = Vec::new();
            let mut trial = reserve[i].clone();
            for (name, worker) in p.resume {
                if several {
                    let secs = resume_secs(i, &name, &worker);
                    if !srt.admit(0.0, &trial, secs).unwrap_or(false) {
                        resume_blocked[i] = Some(srt.cap_reason(&trial));
                        refused_on.push((name, worker));
                        continue;
                    }
                    trial.admit(secs);
                }
                mine.push((name, worker));
            }
            free.retain(|w| !mine.iter().any(|(_, n)| *n == w.name));
            resumes.push(mine);
        }
        // A worker a refused resume asked for and no later pool took is still promised to that
        // Job, as with one pool: not spent, not idle.
        refused_on.retain(|(_, n)| free.iter().any(|w| w.name == *n));
        free.retain(|w| !refused_on.iter().any(|(_, n)| *n == w.name));
        let spent: Vec<String> = if short {
            free.iter().map(|w| w.name.clone()).collect()
        } else {
            Vec::new()
        };
        let resumed_counts: Vec<usize> = resumes.iter().map(Vec::len).collect();
        let all_resumed: Vec<(String, String)> = resumes
            .iter()
            .flatten()
            .chain(&refused_on)
            .cloned()
            .collect();
        let workers = with_resumed_not_idle(view.workers.clone(), &all_resumed);
        let starting: usize = servers
            .iter()
            .map(|(_, r)| r.starting.load(Ordering::SeqCst))
            .sum();
        let slots: usize = servers.iter().map(|(_, r)| r.settings.max_concurrent).sum();
        let plan = plan_pass(
            &workers,
            &spent,
            starting,
            demand,
            slots,
            Duration::from_secs(rt.settings.idle_minutes * 60),
        );
        // Resumes first: their workers are already paid for, so they take the room before a
        // fresh worker does.
        for (i, ((srv, srt), resume)) in servers.iter().zip(resumes).enumerate() {
            for (name, worker) in resume {
                let secs = resume_secs(i, &name, &worker);
                match srt.admit(0.0, &reserve[i], secs) {
                    Ok(true) => {}
                    Ok(false) => {
                        resume_blocked[i] = Some(srt.cap_reason(&reserve[i]));
                        continue;
                    }
                    Err(e) => {
                        eprintln!("jesse-bridge: devjob cloud: {e}");
                        continue;
                    }
                }
                let patch = pin_to_worker(&worker);
                match srv
                    .jobs()
                    .patch(&name, &PatchParams::default(), &Patch::Merge(&patch))
                    .await
                {
                    Ok(_) => {
                        reserve[i].admit(secs);
                        eprintln!(
                            "jesse-bridge: devjob RESUME {name} (cloud{}, on {worker}, up to {} min of extension reserved)",
                            if servers.len() > 1 {
                                format!(" pool {}", srt.settings.pool)
                            } else {
                                String::new()
                            },
                            secs / 60
                        )
                    }
                    Err(e) => eprintln!("jesse-bridge: devjob {name}: could not resume: {e}"),
                }
            }
        }
        // The queued Jobs still without a worker, by pool: what each `up` is for.
        let needs: Vec<usize> = views_by
            .iter()
            .map(|v| v.iter().filter(|v| v.is_queued()).count())
            .zip(resumed_counts)
            .map(|(q, r)| q.saturating_sub(r))
            .collect();
        let up_blocked = self
            .carry_out_pools(
                &servers,
                &plan,
                (&workers, view.at),
                &mut reserve,
                &up_secs,
                needs,
                &view.owner,
            )
            .await;
        for (i, (srv, srt)) in servers.iter().enumerate() {
            *lock(&srt.blocked) = if srt.image_for(&srv.settings.image).is_none() {
                Some(IMAGE_SMOKE_REASON.to_string())
            } else {
                resume_blocked[i].take().or(up_blocked[i].clone())
            };
        }
    }

    /// Start, stop and extend workers as `plan` says. An `up` is admitted only when its own
    /// worst case (its TTL, then `up_secs` of extension) fits beside today's spend and
    /// `reserve`; a busy worker's extension is never refused, and the time it adds (from its
    /// expiry in `workers`, as listed at `seen`) is recorded as spent even past the cap. `up` and `down` take minutes, so each runs as a task of its own and wakes the
    /// watcher when it is done. Returns why a queued run is still waiting, if it is, by pool.
    ///
    /// Each `up` is charged to the first pool, in config order, with a queued Job still
    /// without a worker (`needs`), else, when no pool has one, to `main`; a pool whose cap
    /// refuses one gets no more this pass, and no other pool buys one for its Jobs. An extension is charged to the pool whose Job holds the worker (`owner`).
    #[allow(clippy::too_many_arguments)]
    async fn carry_out_pools(
        &self,
        servers: &[(&DevJobs, &CloudRuntime)],
        plan: &BurstPlan,
        (workers, seen): (&[PoolWorker], tokio::time::Instant),
        reserve: &mut [Reserve],
        up_secs: &[u64],
        mut needs: Vec<usize>,
        owner: &HashMap<String, usize>,
    ) -> Vec<Option<String>> {
        let rt = servers[0].1;
        let mut blocked: Vec<Option<String>> = vec![None; servers.len()];
        let mut refused: HashSet<usize> = HashSet::new();
        for _ in 0..plan.up {
            if let Some(e) = rt.up_backoff() {
                let why = format!("the last kc-burst up failed ({e}); retrying within 5 minutes");
                for b in blocked.iter_mut().filter(|b| b.is_none()) {
                    *b = Some(why.clone());
                }
                break;
            }
            // A worker no pool's queued Job asks for (the plan's own margin) is main's; one a
            // refused pool's Job asks for is bought for no other pool.
            let i = match (0..servers.len()).find(|&i| needs[i] > 0 && !refused.contains(&i)) {
                Some(i) => i,
                None if !refused.contains(&0) && needs.iter().all(|&n| n == 0) => 0,
                None => break,
            };
            let srt = servers[i].1;
            let cost = srt.settings.up_cost();
            match srt.admit(cost, &reserve[i], up_secs[i]) {
                Ok(true) => reserve[i].admit(up_secs[i]),
                Ok(false) => {
                    blocked[i] = Some(srt.cap_reason(&reserve[i]));
                    refused.insert(i);
                    continue;
                }
                Err(e) => {
                    blocked[i] = Some(format!("the cost ledger could not be written: {e}"));
                    refused.insert(i);
                    continue;
                }
            }
            needs[i] = needs[i].saturating_sub(1);
            srt.starting.fetch_add(1, Ordering::SeqCst);
            let burst = rt.burst.clone();
            let starting = srt.starting.clone();
            let last = rt.last_up_error.clone();
            let ledger = srt.ledger.clone();
            let settings = srt.settings.clone();
            let me = self.self_wake();
            tokio::spawn(async move {
                match burst
                    .up(&settings.burst_size, settings.burst_ttl_minutes)
                    .await
                {
                    Ok(run) => eprintln!("jesse-bridge: devjob cloud: worker run {run} is up"),
                    Err(e) => {
                        eprintln!("jesse-bridge: devjob cloud: {e}");
                        refund_in(&ledger, &settings, cost);
                        *lock(&last) = Some((tokio::time::Instant::now(), e));
                    }
                }
                starting.fetch_sub(1, Ordering::SeqCst);
                me.notify_one();
            });
        }
        let starting: usize = servers
            .iter()
            .map(|(_, r)| r.starting.load(Ordering::SeqCst))
            .sum();
        if starting > 0 {
            for b in blocked.iter_mut().filter(|b| b.is_none()) {
                *b = Some("a dev job burst worker is starting (a few minutes)".into());
            }
        }
        for run in &plan.down {
            let burst = rt.burst.clone();
            let run = run.clone();
            let me = self.self_wake();
            tokio::spawn(async move {
                match burst.down(&run).await {
                    Ok(()) => {
                        eprintln!("jesse-bridge: devjob cloud: worker run {run} stopped (idle)")
                    }
                    Err(e) => eprintln!("jesse-bridge: devjob cloud: {e}"),
                }
                me.notify_one();
            });
        }
        // Every worker in `extend` holds a Job ([`plan_burst`]), so none is refused for cost: the
        // time its extension adds is recorded as spent, past the cap if need be. Its expiry is as
        // `workers` saw it at `seen`, less the time taken since.
        for run in &plan.extend {
            let worker = workers.iter().find(|w| w.run == *run);
            let i = worker
                .and_then(|w| owner.get(&w.name))
                .copied()
                .unwrap_or(0);
            let srt = servers[i].1;
            let added = extension_added_secs(
                worker
                    .and_then(|w| w.expires_in)
                    .map(|e| e.saturating_sub(seen.elapsed())),
            );
            let cost = secs_eur(added, srt.settings.hourly_cost_eur);
            match rt.burst.extend(run, EXTEND_BY).await {
                Ok(()) => {
                    match srt.charge(cost) {
                        Ok(true) => eprintln!(
                            "jesse-bridge: devjob cloud: worker run {run} extended (over the daily cap)"
                        ),
                        Ok(false) => {
                            eprintln!("jesse-bridge: devjob cloud: worker run {run} extended")
                        }
                        Err(e) => eprintln!("jesse-bridge: devjob cloud: worker run {run} extended; its cost is kept to record with the next: {e}"),
                    }
                }
                Err(e) => eprintln!("jesse-bridge: devjob cloud: {e}"),
            }
        }
        blocked
    }
}

impl DevJobs {
    /// [`DevJobs::carry_out_pools`] for one pool, `rt`'s: what a pass with no further pool does.
    #[cfg(test)]
    async fn carry_out(
        &self,
        rt: &CloudRuntime,
        plan: &BurstPlan,
        seen: (&[PoolWorker], tokio::time::Instant),
        reserve: &mut Reserve,
        up_secs: u64,
    ) -> Option<String> {
        let mut r = [reserve.clone()];
        let out = self
            .carry_out_pools(
                &[(self, rt)],
                plan,
                seen,
                &mut r,
                &[up_secs],
                vec![0],
                &HashMap::new(),
            )
            .await;
        *reserve = r[0].clone();
        out.into_iter().next().flatten()
    }
}

/// One pool's Jobs and pods, as [`DevJobs::pool`] read them.
type PoolRead = (Vec<(Job, JobView)>, Vec<Pod>);

/// The workers as one pass sees them, for every pool ([`DevJobs::pool`]).
struct PoolView {
    workers: Vec<PoolWorker>,
    /// Per pool, in server order: its released Jobs with no worker yet.
    unplaced: Vec<usize>,
    /// When the expiries were worked out.
    at: tokio::time::Instant,
    /// Which pool's Job holds each busy worker, by node name, as an index into the servers.
    owner: HashMap<String, usize>,
}

impl PoolView {
    /// The workers pool `i`'s Jobs hold.
    fn owned_by(&self, i: usize) -> Vec<PoolWorker> {
        self.workers
            .iter()
            .filter(|w| self.owner.get(&w.name) == Some(&i))
            .cloned()
            .collect()
    }
}

// ---- THE MAILBOX ConfigMap ----------------------------------------------------------------

/// The run's mailbox ConfigMap ([`crate::hostrun::mailbox`]): `steer-<run id>`, one key per
/// message, labelled with the run.
pub fn steer_config_map(namespace: &str, run_id: &str, data: &BTreeMap<String, String>) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": crate::hostrun::mailbox::config_map_name(run_id),
            "namespace": namespace,
            "labels": {
                super::LABEL_DEVJOB: "true",
                LABEL_RUN_ID: if valid_label_value(run_id) { run_id } else { "" },
            },
        },
        "data": data,
    })
}

/// The keys and bodies of a run's messages still waiting for the hook: what its ConfigMap holds
/// when a Job of the run is made.
pub fn waiting_steer(rec: &crate::hostrun::RunRecord) -> BTreeMap<String, String> {
    rec.messages
        .iter()
        .filter(|m| m.waiting() && m.channel == crate::hostrun::mailbox::CHANNEL_TOOL_CALL)
        .map(|m| (m.file_name(), crate::hostrun::mailbox::body(&m.mail())))
        .collect()
}

/// The keys of a run's messages that no longer wait (delivered, or carried into a round): what
/// comes out of its ConfigMap so a later Job of the run never hands them over again.
pub fn settled_steer(rec: &crate::hostrun::RunRecord) -> Vec<String> {
    rec.messages
        .iter()
        .filter(|m| !m.waiting())
        .map(|m| m.file_name())
        .collect()
}

/// The keys of the bridge's own messages to merge the base that a run's ended Job never read: the
/// next Job's prompt starts with that merge, so they come out before one is made.
pub fn unread_merge_steer(rec: &crate::hostrun::RunRecord) -> Vec<String> {
    rec.messages
        .iter()
        .filter(|m| m.merge_base && m.waiting())
        .map(|m| m.file_name())
        .collect()
}

/// How far before the oldest waiting message a delivery read starts: clock skew between the
/// Studio and the worker, with room to spare.
pub const STEER_LOG_SKEW_SECS: i64 = 120;
/// The most of a pod's log one delivery read takes, from the start of its window. A delivery
/// line comes soon after its message reaches the pod, so it is near the start.
pub const STEER_LOG_BYTES: i64 = 64 * 1024 * 1024;

/// The log read that finds a run's deliveries: the agent's log since its oldest message still
/// waiting for the hook was queued (less [`STEER_LOG_SKEW_SECS`]), from the start of that window
/// and not a fixed tail, so no amount of output after a delivery line pushes it out of reach.
/// `None` when nothing waits for the hook.
pub fn steer_log_params(rec: &crate::hostrun::RunRecord, now_ms: u64) -> Option<LogParams> {
    let oldest = rec
        .messages
        .iter()
        .filter(|m| m.waiting() && m.channel == crate::hostrun::mailbox::CHANNEL_TOOL_CALL)
        .filter_map(|m| crate::hostrun::ms_of(&m.queued_at))
        .min()?;
    let secs = (now_ms.saturating_sub(oldest)).div_ceil(1000) as i64;
    Some(LogParams {
        container: Some("agent".into()),
        since_seconds: Some(secs + STEER_LOG_SKEW_SECS),
        limit_bytes: Some(STEER_LOG_BYTES),
        ..LogParams::default()
    })
}

impl DevJobs {
    /// Merge `data` into the run's mailbox ConfigMap, creating it when it is missing.
    pub async fn put_steer(
        &self,
        run_id: &str,
        data: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let name = crate::hostrun::mailbox::config_map_name(run_id);
        let patch = json!({ "data": data });
        for _ in 0..2 {
            match self
                .config_maps()
                .patch(&name, &PatchParams::default(), &Patch::Merge(&patch))
                .await
            {
                Ok(_) => return Ok(()),
                Err(kube::Error::Api(e)) if e.code == 404 => {
                    let cm = serde_json::from_value(steer_config_map(
                        &self.settings.namespace,
                        run_id,
                        data,
                    ))
                    .map_err(|e| e.to_string())?;
                    match self
                        .config_maps()
                        .create(&kube::api::PostParams::default(), &cm)
                        .await
                    {
                        Ok(_) => return Ok(()),
                        // Made meanwhile: patch it on the next turn of the loop.
                        Err(kube::Error::Api(e)) if e.code == 409 => continue,
                        Err(e) => return Err(format!("could not create {name}: {e}")),
                    }
                }
                Err(e) => return Err(format!("could not patch {name}: {e}")),
            }
        }
        Err(format!("{name} could not be written"))
    }

    /// Take `keys` out of the run's mailbox ConfigMap. A missing ConfigMap has none of them.
    pub async fn drop_steer_keys(&self, run_id: &str, keys: &[String]) -> Result<(), String> {
        if keys.is_empty() {
            return Ok(());
        }
        let name = crate::hostrun::mailbox::config_map_name(run_id);
        let data: serde_json::Map<String, Value> =
            keys.iter().map(|k| (k.clone(), Value::Null)).collect();
        let patch = json!({ "data": data });
        match self
            .config_maps()
            .patch(&name, &PatchParams::default(), &Patch::Merge(&patch))
            .await
        {
            Ok(_) => Ok(()),
            Err(kube::Error::Api(e)) if e.code == 404 => Ok(()),
            Err(e) => Err(format!("could not trim {name}: {e}")),
        }
    }

    /// Delete the run's mailbox ConfigMap: its last Job has ended.
    pub async fn delete_steer(&self, run_id: &str) {
        let name = crate::hostrun::mailbox::config_map_name(run_id);
        match self
            .config_maps()
            .delete(&name, &DeleteParams::default())
            .await
        {
            Ok(_) => eprintln!("jesse-bridge: devjob cloud {run_id}: deleted {name}"),
            Err(kube::Error::Api(e)) if e.code == 404 => {}
            Err(e) => {
                eprintln!("jesse-bridge: devjob cloud {run_id}: could not delete {name}: {e}")
            }
        }
    }

    /// The mailbox of a run whose Job is about to be made: created, with every message still
    /// waiting for the hook. A failure is logged; the mount is optional, so the Job still
    /// starts, and the messages reach it at its next round.
    pub(super) async fn prepare_steer(&self, run_id: &str) {
        let Some(studio) = self.studio.get().cloned() else {
            return;
        };
        let id = run_id.to_string();
        let Some(rec) = tokio::task::spawn_blocking(move || studio.get(&id))
            .await
            .ok()
            .flatten()
        else {
            return;
        };
        if let Err(e) = self.put_steer(&rec.run_id, &waiting_steer(&rec)).await {
            eprintln!("jesse-bridge: devjob cloud {run_id}: its mailbox: {e}");
        }
    }

    /// The deliveries of the Job `job`, into its run's record, and the messages that no longer
    /// wait taken out of the run's ConfigMap. The log is read from `pod` since the oldest waiting
    /// message ([`steer_log_params`]); `fallback` is used when there is no pod to read. Answers
    /// the record after it (`None` when no run owns the Job). With the Job `ended`, the bridge's
    /// own messages it never read go too ([`unread_merge_steer`]). An `Err` means the ConfigMap
    /// still holds one of them: the caller must not make a Job that mounts it.
    pub(super) async fn settle_delivered(
        &self,
        job: &str,
        pod: Option<&str>,
        fallback: Option<&str>,
        ended: bool,
    ) -> Result<Option<crate::hostrun::RunRecord>, String> {
        let Some(studio) = self.studio.get().cloned() else {
            return Ok(None);
        };
        let (s, j) = (studio.clone(), job.to_string());
        let Some(rec) = tokio::task::spawn_blocking(move || s.record_of_job(&j))
            .await
            .ok()
            .flatten()
        else {
            return Ok(None);
        };
        let read = match (pod, steer_log_params(&rec, crate::hostrun::now_ms())) {
            (Some(p), Some(lp)) => self.pods().logs(p, &lp).await.ok(),
            _ => None,
        };
        let log = read.as_deref().or(fallback).unwrap_or_default();
        let delivered = crate::hostrun::mailbox::parse_delivered_lines(log);
        let j = job.to_string();
        let rec =
            tokio::task::spawn_blocking(move || studio.cloud_messages_delivered(&j, &delivered))
                .await
                .ok()
                .flatten()
                .unwrap_or(rec);
        let mut keys = settled_steer(&rec);
        if ended {
            keys.extend(unread_merge_steer(&rec));
        }
        self.drop_steer_keys(&rec.run_id, &keys).await?;
        Ok(Some(rec))
    }

    /// Make the Job of a run record a cloud slot took: its mailbox first, with any message sent
    /// while it was being taken, then the Job. A Job that could not be made leaves no mailbox
    /// behind: the run may next run on the Studio, or never again, and the next try makes it
    /// afresh from the record.
    pub(super) async fn make_record_job(
        &self,
        run: &CloudRun,
        run_id: &str,
        origin: &str,
    ) -> Result<Started, String> {
        self.prepare_steer(run_id).await;
        let made = self.create_cloud_run(run, origin).await;
        if made.is_err() {
            self.delete_steer(run_id).await;
        }
        made
    }
}

/// A run record's cancel reaches its Job through the cloud host's server.
impl crate::hostrun::CloudJobs for DevJobs {
    fn steer<'a>(
        &'a self,
        run_id: &'a str,
        key: &'a str,
        body: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            self.runtime()?;
            let data = BTreeMap::from([(key.to_string(), body.to_string())]);
            // The mailbox lives beside the run's Job, in its pool's namespace.
            let pool = self
                .studio
                .get()
                .and_then(|s| s.get(run_id))
                .and_then(|r| r.cloud_pool().map(str::to_string));
            // A run on a pool this bridge no longer has: its Job is in a namespace no server
            // reaches, and no other pool's namespace may hold its message.
            let srv = match &pool {
                Some(p) => self.server_of_pool(p).ok_or_else(|| {
                    format!(
                        "{run_id} runs on cloud pool {p:?}, which this bridge no longer has; \
                         its pools are {}",
                        self.pool_servers()
                            .iter()
                            .filter_map(|s| s.pool_name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?,
                None => self,
            };
            srv.put_steer(run_id, &data).await
        })
    }

    fn default_agent(&self) -> super::Agent {
        self.default_agent
    }

    fn wake(&self) {
        self.wake.notify_one();
    }

    fn cancel<'a>(
        &'a self,
        job: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<crate::hostrun::CloudCancel, String>> + Send + 'a>>
    {
        Box::pin(async move {
            match self.stop_job(job).await {
                Ok((_, how)) => Ok(how),
                // Finished already: the watcher reports it and ends the run.
                Err(e) if e.ends_with("has already finished") => {
                    Ok(crate::hostrun::CloudCancel::Stopping)
                }
                Err(e) => Err(e),
            }
        })
    }
}

pub mod channel;
pub mod pools;
pub use pools::*;

#[cfg(test)]
mod tests;
