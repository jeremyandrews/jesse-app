//! **CODING AGENTS ON THE STUDIO** (`hostrun`) — long coding agent runs on this Mac, outside any
//! turn, with no clock.
//!
//! ---- WHAT IT DOES ----------------------------------------------------------------
//!
//! A run is started from the app (`POST /jesse/runs` with a strand item or a draft path), from a
//! chat turn (`devjob_start` with `host: "studio"`), or from a `kind = "devjob"` strand schedule
//! entry whose draft says `devjob-repo` and `devjob-host: studio`. A person's start needs neither
//! key: asking is the opt in ([`OptIn`]). All three go through [`HostRuns::create`]. The bridge gives
//! the run its own git worktree of a shared bare clone, its own branch and its own
//! `CARGO_TARGET_DIR` and `TMPDIR` (both inside its run directory, [`disk`]), then starts `jesse-runner` as **its own launchd job**
//! (`<ns>.jesse-run.<run_id>`, `<ns>` the bridge's own label's namespace). The runner runs `claude -p` in the worktree and writes the
//! stream, the exit and the agent's report into the run directory. A run outlives the bridge:
//! a restart or a deploy of the bridge does not touch it.
//!
//! The watcher ([`HostRuns::run_watcher`]), a background task owned by no turn, reads every run
//! directory every [`WATCH_INTERVAL`]: it writes each finished round's report into the Inbox
//! byte for byte, pushes, sends the strand one agent turn, notices a quiet or an interrupted
//! run (and gives an interrupted one a single automatic round), pauses a run the plan's usage
//! limit stopped and resumes it at the reset, starts queued runs when the caps, the disk and the
//! limit allow, and cleans up.
//!
//! ---- WHY NOT A CHAT TURN -----------------------------------------------------------
//!
//! A chat turn is one child tied to one request and keeps its run limit (`JESSE_TIMEOUT` under
//! `HARD_TIMEOUT_CEILING`). Long work belongs here, where **nothing ends a run because of
//! elapsed time**: a quiet run is reported (`stalled_since`), never killed.
//!
//! ---- RESTART SAFETY ------------------------------------------------------------------
//!
//! **ALL STATE IS ON DISK**, in `<root>/runs/<run_id>/run.json`, written atomically under a
//! `flock` that the bridge and the runner both take ([`update_run`]). Nothing about a run is
//! kept in memory between passes. A round's report is written once: its Inbox file names the
//! run and the round in its front matter ([`find_existing_report`]), and the round records the
//! path, so a bridge that dies between the two writes nothing again.
//!
//! ---- WHAT IT NEVER DOES ---------------------------------------------------------------
//!
//! It writes nothing under `Strands/` or `Projects/drafts/`; its only vault writes are the Inbox
//! reports, and strand bookkeeping is left to the two agent turns it sends. It deletes nothing
//! outside `root` except the DerivedData folders a run recorded as its own, the orphaned cargo
//! build folders the hourly sweep finds in the system temp folders, and what `docker` prunes of
//! its own leftovers ([`disk`]), and never a run directory.
//!
//! **IT NEVER DELETES WORK THAT EXISTS ONLY ON THIS MACHINE.** Every removal of a run's worktrees
//! (the hourly [`HostRuns::cleanup`], a paused run's after [`PAUSED_KEEP_DAYS`], the disk cap's
//! [`HostRuns::space_pass`]) covers every git worktree under the run directory, the agent's own
//! as well as the bridge's, and goes through [`git::remove_worktree`]: what no remote branch and
//! no saved ref holds is saved first ([`git::save_work`], `jesse/<branch>-wip` on origin), and a
//! worktree whose save fails is kept. A round that stops saves the same way, and a reply to a run
//! whose worktree is gone restores it from that saved work ([`git::restore_worktree`]).

pub mod attention;
pub mod author;
pub mod cloud;
pub mod disk;
pub mod git;
pub mod knownred;
pub mod land;
pub mod mailbox;
pub mod mainhealth;
pub mod mergebase;
pub mod pace;
pub mod review;
pub mod runner;
pub mod stream;
pub mod sys;
pub mod trial;
pub mod work;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use serde::Serialize;

use crate::devjob::{is_local_repo, local_repo, valid_repo, valid_slug, Notifier};
use crate::strandjobs::{fm, DRAFTS_DIR};
use crate::strands::{parse_strand, resolve_target, StrandSection, ARCHIVE_SEGMENT, STRANDS_DIR};
use crate::*;

pub use self::land::{
    land_text, LandNeed, Landing, AUTO_LAND, LAND_CHECK_EVERY_MS, LAND_PER_REPO, LAND_RED_WAIT_MS,
    LAND_ROUND_CAP,
};
use self::pace::{PaceAccount, PaceHold, PaceSettings, PaceState, UsageReader, WAITING_PACING};
use self::review::{Finding, Review, ReviewStatus, AUTO_REVIEW};
use self::sys::{Forge, Launcher, PrState, PullMerge};
pub use self::trial::{pool_trial, PoolTrial};

// ---- CONSTANTS -----------------------------------------------------------------------

/// The default `[hostrun] root`, under the bridge user's home.
pub const DEFAULT_ROOT: &str = "jesse-runs";
/// The default `[hostrun] local_checkout_root`, under the bridge user's home: where a plain,
/// readable checkout of each local repository's `main` is kept.
pub const DEFAULT_LOCAL_CHECKOUT_ROOT: &str = "jesse/Code/local";
/// The local repository a loose draft that names none goes to.
pub const LOCAL_SCRATCH: &str = "scratch";
pub const DEFAULT_MAX_CONCURRENT: usize = 3;
pub const DEFAULT_MAX_PER_REPO: usize = 1;
pub const DEFAULT_STALL_MINUTES: u64 = 60;
pub const DEFAULT_PERMISSION_MODE: &str = "bypassPermissions";
pub const DEFAULT_KEEP_DAYS: u64 = 7;
pub const DEFAULT_AUTO_RESUME_INTERRUPTED: bool = true;
pub const DEFAULT_MIN_FREE_GB: u64 = 100;
pub const DEFAULT_MAX_TOTAL_GB: u64 = 300;
/// How long a `needs_you` or `interrupted` run keeps its worktree.
pub const PAUSED_KEEP_DAYS: u64 = 30;
/// After this many days a finished run's `stream.jsonl` is gzipped.
pub const GZIP_AFTER_DAYS: u64 = 7;
/// SIGTERM, then SIGKILL this long after.
pub const CANCEL_GRACE_MS: u64 = 30_000;
/// A `running` run is only judged interrupted once its round is this old.
const INTERRUPT_SETTLE_MS: u64 = 10_000;
/// Every permission mode `claude --help` lists on 2.1.319.
pub const PERMISSION_MODES: [&str; 6] = [
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "manual",
    "dontAsk",
    "plan",
];

/// How often the watcher reads the run directories when nothing wakes it.
pub const WATCH_INTERVAL: Duration = Duration::from_secs(15);
/// How often the cleanup runs.
pub const CLEANUP_EVERY_MS: u64 = 60 * 60 * 1000;
/// How often the reconcile runs (and once at start).
pub const RECONCILE_EVERY_MS: u64 = 24 * 60 * 60 * 1000;
/// Under disk pressure the space pass runs the orphan sweep at most this often.
pub const SPACE_SWEEP_EVERY_MS: u64 = 10 * 60 * 1000;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const GB: u64 = 1024 * 1024 * 1024;

/// Log lines a fallback report carries.
pub const FALLBACK_LOG_LINES: usize = 200;
/// Default and most lines `GET /jesse/runs/:id/log` serves.
pub const LOG_DEFAULT: usize = 40;
pub const LOG_MAX: usize = 500;
/// The longest branch slug taken from an item's text.
pub const BRANCH_TEXT_CHARS: usize = 40;

/// The first line of a report that asks for a decision.
pub const NEEDS_YOU_PREFIX: &str = "NEEDS YOU:";
/// The first line of a report whose only blocker is Jeremy merging a pull request the run may
/// not merge itself: the run is `awaiting_merge` and resumes by itself once it merges.
pub const AWAITING_MERGE_PREFIX: &str = "AWAITING MERGE:";
/// [`Round::auto`] of the round a merge of an `awaiting_merge` run's pull request queues.
pub const AUTO_MERGE: &str = "merge";
/// How often the watcher reads an `awaiting_merge` run's pull request.
pub const MERGE_CHECK_EVERY_MS: u64 = 5 * 60 * 1000;
/// How often a fresh "Merge needed" push goes out while the pull request stays open.
pub const MERGE_PUSH_EVERY_MS: u64 = 24 * 60 * 60 * 1000;
/// `MergeWait::ended` when Jeremy answers the run before the merge.
pub const MERGE_WAIT_ANSWERED: &str = "answered";
/// The title of the push that asks Jeremy for a merge.
pub const MERGE_PUSH_TITLE: &str = "Merge needed";
/// The reply that resumes a run from the app, and the round a run paused for the usage limit
/// gets at its `resume_at`.
pub const CONTINUE_TEXT: &str = "Continue where you left off.";
/// The one automatic round an interrupted run gets (`[hostrun] auto_resume_interrupted`).
pub const RESTART_TEXT: &str =
    "Continue where you left off. The machine restarted during your previous round.";
/// [`Round::auto`] of the round a usage limit pause queues at its `resume_at`.
pub const AUTO_LIMIT: &str = "limit";
/// [`Round::auto`] of the one round an interrupted run gets by itself.
pub const AUTO_RESTART: &str = "restart";
/// A pause for the usage limit whose event names no reset waits this long, and so does each
/// retry that meets the limit again with no reset named.
pub const LIMIT_RETRY_MS: u64 = 60 * 60 * 1000;
/// The owner whose repositories get `[<run_id>]` on pull request titles by default.
pub const TITLE_TAG_OWNER: &str = "jeremyandrews";
/// The front matter key that sends a draft to the Studio.
pub const HOST_KEY: &str = "devjob-host";
/// The `origin` of the agent turns this module sends.
pub const STUDIO_RUN_ORIGIN: &str = "studio-run";
/// `closed_reason` a bridge before 0.226.0 gave a queued run a free cloud slot took
/// (`devjob-host: any`), then ` as <job>` once its Job existed. No run is closed so any more (the
/// run keeps its record on the cloud); kept to read the records written then.
pub const MOVED_TO_CLOUD: &str = "moved to the cloud";
/// `closed_reason` when Jeremy closes a run and gives no reason.
pub const CLOSED_BY_JEREMY: &str = "closed by Jeremy";
/// `closed_reason` when the run's Drafts line is checked or sits under `### Done`.
pub const CLOSED_ITEM_TICKED: &str = "item ticked";
/// `closed_reason` when every report of the run has moved to `Inbox/archive/`.
pub const CLOSED_REPORT_ARCHIVED: &str = "report archived";
/// The longest reason a close takes.
pub const MAX_CLOSE_REASON_BYTES: usize = 500;
/// Where an archived Inbox report goes, under the notes directory.
pub const INBOX_ARCHIVE_DIR: &str = "Inbox/archive";
/// `archived_reason` when Jeremy archives a run, and the `closed_reason` of a `needs_you` or
/// `interrupted` run his archive closes first.
pub const ARCHIVED_BY_JEREMY: &str = "archived by Jeremy";
/// `archived_reason` when the run's Drafts line is checked or sits under `### Done`.
pub const ARCHIVED_ITEM_TICKED: &str = "item ticked";
/// `archived_reason` when every report of the run has moved to `Inbox/archive/`.
pub const ARCHIVED_REPORT_ARCHIVED: &str = "report archived";
/// A finished run is archived by itself this many days after its last status change.
pub const AUTO_ARCHIVE_AFTER_DAYS: u64 = 14;
/// `archived_reason` when the run finished more than [`AUTO_ARCHIVE_AFTER_DAYS`] ago.
pub const ARCHIVED_AGED: &str = "finished over 14 days ago";

/// The environment a run may see, by name. Everything else (every bridge secret, the APNs key,
/// the gateway's credentials, the model tokens) is stripped. `JESSE_RUN_ID`, `JESSE_RUN_REPORT`,
/// `CARGO_TARGET_DIR` and `TMPDIR` are set by the runner itself (`TMPDIR` here is the runner's
/// own, which the run's `<run dir>/tmp` replaces: [`runner::build_dirs`]).
pub const ENV_ALLOWLIST: [&str; 20] = [
    "HOME",
    "PATH",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "SHELL",
    "TERM",
    "TZ",
    // git and gh over SSH, and gh's own config.
    "SSH_AUTH_SOCK",
    "GH_CONFIG_DIR",
    "GIT_CONFIG_GLOBAL",
    // cargo and rustup.
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    // xcodebuild, xcrun and the simulator.
    "DEVELOPER_DIR",
    "SDKROOT",
    "__CF_USER_TEXT_ENCODING",
];

// ---- SETTINGS ------------------------------------------------------------------------

/// `[hostrun.repos."owner/name"]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoCapToml {
    pub max_concurrent: Option<usize>,
    /// `KEY=value` lines added to the agent's environment for this repository's runs. The
    /// values are read by the runner when a round starts and go nowhere else.
    pub env_file: Option<PathBuf>,
    /// Whether the generated section asks for `[<run_id>]` at the start of the pull request
    /// title. Default: true for [`TITLE_TAG_OWNER`]'s repositories, false otherwise.
    pub pr_title_tag: Option<bool>,
}

/// `[hostrun]` in the bridge TOML.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostRunToml {
    #[serde(default)]
    pub enabled: bool,
    pub root: Option<PathBuf>,
    pub max_concurrent: Option<usize>,
    pub max_per_repo: Option<usize>,
    #[serde(default)]
    pub repos: BTreeMap<String, RepoCapToml>,
    pub stall_minutes: Option<u64>,
    pub permission_mode: Option<String>,
    pub claude: Option<String>,
    pub keep_days: Option<u64>,
    pub min_free_gb: Option<u64>,
    pub max_total_gb: Option<u64>,
    /// The launchd label prefix of the runs. Default: from the bridge's own label.
    pub label_prefix: Option<String>,
    /// An `interrupted` run gets one automatic round. Default true.
    pub auto_resume_interrupted: Option<bool>,
    /// Where the readable checkout of each local repository's `main` is kept. Default
    /// [`DEFAULT_LOCAL_CHECKOUT_ROOT`] under the home; `~` is expanded.
    pub local_checkout_root: Option<PathBuf>,
    /// How long one reviewer answer may take, in minutes. Default
    /// [`review::DEFAULT_REVIEW_TIMEOUT_MINUTES`].
    pub review_timeout_minutes: Option<u64>,
    /// Who reviews a Studio run that names no reviewer and does not say `none`: registry ids,
    /// at most [`review::MAX_REVIEWERS`]. Default [`review::DEFAULT_REVIEWERS`]; `[]` turns the
    /// default off for the whole bridge.
    pub default_reviewers: Option<Vec<String>>,
    /// Who stands in for a default reviewer that is unknown or unhealthy: registry ids, tried in
    /// order. Default [`review::DEFAULT_FALLBACK_REVIEWERS`]; `[]` means no fallback, and a
    /// default that is down stays the reviewer: its review fails, and the run asks Jeremy. The
    /// same list gives the one retry of a failed start review.
    pub fallback_reviewers: Option<Vec<String>>,
    /// The folders whose direct children the hourly orphan sweep looks at ([`disk::orphan_sweep`]).
    /// Default `/private/tmp` and the bridge user's `$TMPDIR`; `[]` turns the sweep off.
    pub orphan_sweep_roots: Option<Vec<PathBuf>>,
    /// How long, in hours, an orphaned build folder must have gone unwritten before the sweep
    /// removes it. Default [`disk::DEFAULT_SWEEP_MIN_AGE_HOURS`].
    pub orphan_sweep_min_age_hours: Option<u64>,
    /// The daily Docker prune of stopped containers, unused anonymous volumes, dangling images and
    /// old build cache ([`disk::docker_prune`]). Default true.
    pub docker_prune: Option<bool>,
}

/// Where the running [`HostRuns`] lives once `main` has built it.
#[derive(Clone, Default)]
pub struct HostRunSlot(pub Arc<OnceLock<Arc<HostRuns>>>);

impl std::fmt::Debug for HostRunSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HostRunSlot(running: {})", self.0.get().is_some())
    }
}

/// `[hostrun]`, resolved.
#[derive(Debug, Clone)]
pub struct HostRunSettings {
    pub enabled: bool,
    pub root: PathBuf,
    pub max_concurrent: usize,
    pub max_per_repo: usize,
    /// `owner/name` → its own cap. Keys are checked by [`HostRunSettings::problems`].
    pub repo_caps: BTreeMap<String, usize>,
    /// `owner/name` → its `env_file`, with `~` expanded.
    pub repo_env_files: BTreeMap<String, PathBuf>,
    /// `owner/name` → its `pr_title_tag`, where one is set.
    pub repo_title_tags: BTreeMap<String, bool>,
    /// Every key of `[hostrun.repos]`, for [`HostRunSettings::problems`].
    pub repo_keys: Vec<String>,
    pub auto_resume_interrupted: bool,
    pub stall_minutes: u64,
    pub permission_mode: String,
    /// The `claude` binary as configured (or the bridge's own `JESSE_CLAUDE_BIN`).
    pub claude: String,
    pub keep_days: u64,
    pub min_free_bytes: u64,
    pub max_total_bytes: u64,
    /// The bridge user's home.
    pub home: PathBuf,
    /// The runner binary: beside the bridge's own executable, else on `PATH`.
    pub runner: PathBuf,
    /// Xcode's DerivedData folder.
    pub derived_data_root: PathBuf,
    /// The clone URL prefix: `https://github.com/` (a test points it at a local folder).
    pub remote_base: String,
    /// `<ns>.jesse-run.`: a run's label is this and its id.
    pub label_prefix: String,
    /// `<local_checkout_root>/<name>` is a plain checkout of `local/<name>`'s `main`, brought
    /// up to date after each finished round of a run on it.
    pub local_checkout_root: PathBuf,
    /// How long one reviewer answer may take, in minutes.
    pub review_timeout_minutes: u64,
    /// Who reviews a run that names no reviewer ([`HostRunToml::default_reviewers`]).
    pub default_reviewers: Vec<String>,
    /// Who stands in for a down default ([`HostRunToml::fallback_reviewers`]).
    pub fallback_reviewers: Vec<String>,
    /// A start on a repository with pull requests may go without a reviewer. Exists only in
    /// unit test builds: the fixtures of behavior that is not about review set it, so their
    /// runs need no reviewer ([`HostRuns::start`]). A bridge never has it.
    #[cfg(test)]
    pub unreviewed_starts: bool,
    pub service: HostRunSlot,
    /// `<state_dir>/attribution`: the bridge's git hooks and Claude Code settings, which every
    /// round's agent is pointed at ([`crate::attribution`]). `None` without a state dir.
    pub attribution_dir: Option<PathBuf>,
    /// The orphan sweep's roots ([`HostRunToml::orphan_sweep_roots`]); empty: no sweep.
    pub sweep_roots: Vec<PathBuf>,
    /// The orphan sweep's age, in ms.
    pub sweep_min_age_ms: u64,
    /// Whether the daily Docker prune runs ([`HostRunToml::docker_prune`]).
    pub docker_prune: bool,
}

impl Default for HostRunSettings {
    fn default() -> Self {
        HostRunSettings::from_toml(None, "", "claude")
    }
}

fn expand_home(p: &Path, home: &str) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) if !home.is_empty() => Path::new(home).join(rest),
        _ => p.to_path_buf(),
    }
}

/// The runner binary beside the running executable, else the bare name.
fn default_runner() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("jesse-runner")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("jesse-runner"))
}

impl HostRunSettings {
    /// Whether a start on a repository with pull requests may go without a reviewer: never on
    /// a bridge, only for unit test fixtures ([`HostRunSettings::unreviewed_starts`]).
    fn may_start_unreviewed(&self) -> bool {
        #[cfg(test)]
        return self.unreviewed_starts;
        #[cfg(not(test))]
        false
    }

    /// `claude_bin` is what the bridge runs for its own turns (`JESSE_CLAUDE_BIN`, else
    /// `claude`), the default for `[hostrun] claude`.
    ///
    /// Built this way (not for the host), the orphan sweep and the Docker prune are off unless
    /// the TOML turns them on: a test's service never touches the real temp folders or Docker.
    pub fn from_toml(t: Option<HostRunToml>, home: &str, claude_bin: &str) -> HostRunSettings {
        HostRunSettings::from_toml_on(t, home, claude_bin, None)
    }

    /// [`Self::from_toml`] for the bridge's own host: what the TOML leaves out, the orphan sweep
    /// and the Docker prune take their defaults from (`/private/tmp` and `user_tmp`, the bridge
    /// user's `$TMPDIR` as the bridge started with it; Docker on).
    pub fn for_host(
        t: Option<HostRunToml>,
        home: &str,
        claude_bin: &str,
        user_tmp: Option<PathBuf>,
    ) -> HostRunSettings {
        HostRunSettings::from_toml_on(t, home, claude_bin, Some(user_tmp))
    }

    fn from_toml_on(
        t: Option<HostRunToml>,
        home: &str,
        claude_bin: &str,
        host: Option<Option<PathBuf>>,
    ) -> HostRunSettings {
        let t = t.unwrap_or_default();
        let sweep_roots = match (&t.orphan_sweep_roots, &host) {
            (Some(v), _) => v.iter().map(|p| expand_home(p, home)).collect(),
            (None, Some(user_tmp)) => disk::default_sweep_roots(user_tmp.clone()),
            (None, None) => Vec::new(),
        };
        let docker_prune = t.docker_prune.unwrap_or(host.is_some());
        let sweep_min_age_ms = t
            .orphan_sweep_min_age_hours
            .unwrap_or(disk::DEFAULT_SWEEP_MIN_AGE_HOURS)
            .saturating_mul(60 * 60 * 1000);
        let root = match t.root {
            Some(p) => expand_home(&p, home),
            None => Path::new(home).join(DEFAULT_ROOT),
        };
        HostRunSettings {
            enabled: t.enabled,
            root,
            max_concurrent: t.max_concurrent.unwrap_or(DEFAULT_MAX_CONCURRENT),
            max_per_repo: t.max_per_repo.unwrap_or(DEFAULT_MAX_PER_REPO),
            repo_caps: t
                .repos
                .iter()
                .filter_map(|(k, v)| v.max_concurrent.map(|c| (k.clone(), c)))
                .collect(),
            repo_env_files: t
                .repos
                .iter()
                .filter_map(|(k, v)| {
                    v.env_file
                        .as_ref()
                        .map(|p| (k.clone(), expand_home(p, home)))
                })
                .collect(),
            repo_title_tags: t
                .repos
                .iter()
                .filter_map(|(k, v)| v.pr_title_tag.map(|b| (k.clone(), b)))
                .collect(),
            repo_keys: t.repos.keys().cloned().collect(),
            auto_resume_interrupted: t
                .auto_resume_interrupted
                .unwrap_or(DEFAULT_AUTO_RESUME_INTERRUPTED),
            stall_minutes: t.stall_minutes.unwrap_or(DEFAULT_STALL_MINUTES),
            permission_mode: t
                .permission_mode
                .unwrap_or_else(|| DEFAULT_PERMISSION_MODE.to_string()),
            claude: t.claude.unwrap_or_else(|| claude_bin.to_string()),
            keep_days: t.keep_days.unwrap_or(DEFAULT_KEEP_DAYS),
            min_free_bytes: t
                .min_free_gb
                .unwrap_or(DEFAULT_MIN_FREE_GB)
                .saturating_mul(GB),
            max_total_bytes: t
                .max_total_gb
                .unwrap_or(DEFAULT_MAX_TOTAL_GB)
                .saturating_mul(GB),
            home: PathBuf::from(home),
            runner: default_runner(),
            derived_data_root: Path::new(home).join("Library/Developer/Xcode/DerivedData"),
            remote_base: "https://github.com/".to_string(),
            label_prefix: t.label_prefix.unwrap_or_else(|| {
                sys::label_prefix_from(std::env::var("XPC_SERVICE_NAME").ok().as_deref())
            }),
            local_checkout_root: match t.local_checkout_root {
                Some(p) => expand_home(&p, home),
                None => Path::new(home).join(DEFAULT_LOCAL_CHECKOUT_ROOT),
            },
            review_timeout_minutes: t
                .review_timeout_minutes
                .unwrap_or(review::DEFAULT_REVIEW_TIMEOUT_MINUTES),
            default_reviewers: t.default_reviewers.unwrap_or_else(|| {
                review::DEFAULT_REVIEWERS
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            }),
            fallback_reviewers: t.fallback_reviewers.unwrap_or_else(|| {
                review::DEFAULT_FALLBACK_REVIEWERS
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            }),
            #[cfg(test)]
            unreviewed_starts: false,
            service: HostRunSlot::default(),
            attribution_dir: None,
            sweep_roots,
            sweep_min_age_ms,
            docker_prune,
        }
    }

    /// The running service, when `[hostrun] enabled` and startup built it.
    pub fn service(&self) -> Option<Arc<HostRuns>> {
        self.service.0.get().cloned()
    }

    /// The cap for one repository.
    pub fn repo_cap(&self, repo: &str) -> usize {
        self.repo_caps
            .get(repo)
            .copied()
            .unwrap_or(self.max_per_repo)
    }

    /// Whether the generated section asks for `[<run_id>]` on the pull request title.
    pub fn pr_title_tag(&self, repo: &str) -> bool {
        self.repo_title_tags.get(repo).copied().unwrap_or_else(|| {
            repo.split_once('/')
                .is_some_and(|(owner, _)| owner == TITLE_TAG_OWNER)
        })
    }

    /// The repository's `env_file`, if it has one.
    pub fn env_file(&self, repo: &str) -> Option<&Path> {
        self.repo_env_files.get(repo).map(PathBuf::as_path)
    }

    /// The `claude` binary, resolved to a file.
    pub fn claude_path(&self) -> Option<PathBuf> {
        sys::resolve_program(&self.claude, None)
    }

    /// The runner binary, resolved to a file.
    pub fn runner_path(&self) -> Option<PathBuf> {
        sys::resolve_program(&self.runner.to_string_lossy(), None)
    }

    /// `jesse-hook`, beside the runner, where the runner looks for it
    /// ([`runner::sibling_hook`]): without it a run's agent has no steer hook.
    pub fn steer_hook(&self) -> Option<PathBuf> {
        let hook = self.runner_path()?.parent()?.join("jesse-hook");
        hook.is_file().then_some(hook)
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }

    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs_dir().join(run_id)
    }

    /// The launchd label of one run.
    pub fn label(&self, run_id: &str) -> String {
        format!("{}{run_id}", self.label_prefix)
    }

    /// The readable checkout of a local repository's `main`: `<local_checkout_root>/<name>`.
    pub fn local_checkout(&self, repo: &str) -> Option<PathBuf> {
        if !is_local_repo(repo) {
            return None;
        }
        let (_, name) = repo.split_once('/')?;
        Some(self.local_checkout_root.join(name))
    }

    /// The clone URL of `owner/name`. Never asked for a local repository, which has none.
    pub fn repo_url(&self, repo: &str) -> String {
        format!("{}{repo}.git", self.remote_base)
    }

    /// Why this table may not boot, by name. Empty when it is off: nothing is touched then.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.enabled {
            return out;
        }
        match std::fs::create_dir_all(&self.root) {
            Err(e) => out.push(format!(
                "[hostrun] root {} is unwritable: {e}",
                self.root.display()
            )),
            Ok(()) => {
                let probe = self
                    .root
                    .join(format!(".write-probe-{}", std::process::id()));
                match std::fs::write(&probe, b"") {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&probe);
                    }
                    Err(e) => out.push(format!(
                        "[hostrun] root {} is unwritable: {e}",
                        self.root.display()
                    )),
                }
            }
        }
        match (sys::volume_of(&self.root), sys::volume_of(&self.home)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(_), Some(_)) => out.push(format!(
                "[hostrun] root {} is on a different volume than {}",
                self.root.display(),
                self.home.display()
            )),
            _ => out.push(format!(
                "[hostrun] root {}: its volume could not be read",
                self.root.display()
            )),
        }
        if self.claude_path().is_none() {
            out.push(format!(
                "[hostrun] claude {:?} is missing or not executable",
                self.claude
            ));
        }
        if self.runner_path().is_none() {
            out.push(format!(
                "[hostrun] the runner {} is missing (it is installed beside the bridge)",
                self.runner.display()
            ));
        }
        if !PERMISSION_MODES.contains(&self.permission_mode.as_str()) {
            out.push(format!(
                "[hostrun] permission_mode {:?} is not one of {}",
                self.permission_mode,
                PERMISSION_MODES.join(", ")
            ));
        }
        if self.max_concurrent == 0 {
            out.push("[hostrun] max_concurrent must be at least 1".into());
        }
        // A root of the orphan sweep is a folder whose direct children it may remove: never a
        // relative path, `/`, the home or the runs root itself.
        for r in &self.sweep_roots {
            if !r.is_absolute()
                || r.parent().is_none()
                || r == &self.home
                || r == &self.root
                || self.root.starts_with(r)
                || r.starts_with(&self.root)
            {
                out.push(format!(
                    "[hostrun] orphan_sweep_roots: {} may not be swept (an absolute temp folder, \
                     not /, the home, one holding root, or one inside it)",
                    r.display()
                ));
            }
        }
        if self.max_per_repo == 0 {
            out.push("[hostrun] max_per_repo must be at least 1".into());
        }
        for repo in &self.repo_keys {
            if !valid_repo(repo) {
                out.push(format!("[hostrun.repos.{repo:?}] is not owner/name"));
            }
        }
        for (repo, cap) in &self.repo_caps {
            if *cap == 0 {
                out.push(format!(
                    "[hostrun.repos.{repo:?}] max_concurrent must be at least 1"
                ));
            }
        }
        if self.label_prefix.is_empty()
            || !self.label_prefix.ends_with('.')
            || !self
                .label_prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            out.push(format!(
                "[hostrun] label_prefix {:?} is not a reverse-DNS prefix ending in a dot",
                self.label_prefix
            ));
        }
        if self.stall_minutes == 0 {
            out.push("[hostrun] stall_minutes must be at least 1".into());
        }
        if self.review_timeout_minutes == 0 {
            out.push("[hostrun] review_timeout_minutes must be at least 1".into());
        }
        // `[]` is allowed (no default review); `["none"]` would be the same thing said
        // ambiguously, and is refused with the rest.
        if !self.default_reviewers.is_empty() {
            let arg = review::ReviewerArg::Many(self.default_reviewers.clone());
            match review::choose(Some(&arg)) {
                Ok(review::ReviewerChoice::Ids(_)) => {}
                Ok(_) => out.push(
                    "[hostrun] default_reviewers: write [] for no default review, not \"none\""
                        .into(),
                ),
                Err(e) => out.push(format!("[hostrun] default_reviewers: {e}")),
            }
        }
        if !self.fallback_reviewers.is_empty() {
            let arg = review::ReviewerArg::Many(self.fallback_reviewers.clone());
            match review::choose(Some(&arg)) {
                Ok(review::ReviewerChoice::Ids(_)) => {}
                Ok(_) => out.push(
                    "[hostrun] fallback_reviewers: write [] for no fallback, not \"none\"".into(),
                ),
                Err(e) => out.push(format!("[hostrun] fallback_reviewers: {e}")),
            }
        }
        let lcr = &self.local_checkout_root;
        if !lcr.is_absolute() {
            out.push(format!(
                "[hostrun] local_checkout_root {} is not an absolute path",
                lcr.display()
            ));
        } else if sys::is_under(lcr, &self.root) || sys::is_under(&self.root, lcr) {
            // Bridge sessions read the checkout and must not read the run root.
            out.push(format!(
                "[hostrun] local_checkout_root {} overlaps root {}",
                lcr.display(),
                self.root.display()
            ));
        } else if let Err(e) = std::fs::create_dir_all(lcr) {
            out.push(format!(
                "[hostrun] local_checkout_root {} is unwritable: {e}",
                lcr.display()
            ));
        }
        out
    }
}

/// The startup gate's `[hostrun]` half.
pub fn validate_hostrun(cfg: &Config) -> Vec<ConfigError> {
    cfg.hostrun
        .problems()
        .into_iter()
        .map(|message| ConfigError {
            model: None,
            message,
        })
        .collect()
}

// ---- THE RECORD ----------------------------------------------------------------------

/// How soon a queued run wants a slot: four fixed levels, stored by name. The queue pass starts
/// the highest eligible one first ([`queue_order`]); a priority never stops, pauses or overtakes
/// a running run, and never bypasses a cap, the usage limit hold or the disk check.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

/// The front matter key that sets a draft's run's priority.
pub const PRIORITY_KEY: &str = "devjob-priority";

impl Priority {
    /// Every level, lowest first: the names a start, a draft and `devjob_priority` accept.
    pub const NAMES: [&'static str; 4] = ["low", "normal", "high", "urgent"];

    pub fn label(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }

    /// A level by its name, case and surrounding space ignored. Anything else is refused,
    /// never read as `normal`.
    pub fn parse(s: &str) -> Result<Priority, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "low" => Ok(Priority::Low),
            "normal" => Ok(Priority::Normal),
            "high" => Ok(Priority::High),
            "urgent" => Ok(Priority::Urgent),
            _ => Err(format!(
                "priority {:?} is not one of {}",
                s.trim(),
                Priority::NAMES.join(", ")
            )),
        }
    }

    pub fn is_normal(&self) -> bool {
        *self == Priority::Normal
    }
}

/// One change of a queued run's priority (`devjob_priority`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriorityChange {
    /// When (RFC 3339).
    pub at: String,
    pub from: Priority,
    pub to: Priority,
}

/// The order queued runs start in: the watcher's own resumed rounds first (a run the usage limit
/// or a restart stopped gets its slot back before new work takes it), then priority, highest
/// first, then the order of the wait (`queued_at`, else `created_at`), then the run id. With
/// every run `normal` this is the order before priorities existed. The normal round a land round
/// handed its work to ([`land::AUTO_HANDOFF`]) is ordinary work and waits by its priority, as
/// does the round a red `main` held ([`mainhealth::AUTO_MAIN_GREEN`]).
pub fn queue_order(a: &RunRecord, b: &RunRecord) -> std::cmp::Ordering {
    queue_order_ranked(a, b, &HashMap::new())
}

/// [`queue_order`] with each run's place against its repository's red `main` (DJ77,
/// [`mainhealth::rank`]) between priority and the order of the wait: within one priority a run
/// that names the fix goes first and one that names a failing test or its file last. A run with
/// no rank in `ranks` is [`mainhealth::Rank::Clear`]. Priority order across levels is unchanged.
pub fn queue_order_ranked(
    a: &RunRecord,
    b: &RunRecord,
    ranks: &HashMap<String, mainhealth::Rank>,
) -> std::cmp::Ordering {
    let resumed = |r: &RunRecord| {
        r.round()
            .and_then(|x| x.auto.as_deref())
            .is_some_and(|a| a != land::AUTO_HANDOFF && a != mainhealth::AUTO_MAIN_GREEN)
    };
    let rank = |r: &RunRecord| {
        ranks
            .get(&r.run_id)
            .copied()
            .unwrap_or(mainhealth::Rank::Clear)
    };
    let qa = a.queued_at.as_deref().unwrap_or(&a.created_at);
    let qb = b.queued_at.as_deref().unwrap_or(&b.created_at);
    resumed(b)
        .cmp(&resumed(a))
        .then(b.priority.cmp(&a.priority))
        .then(rank(a).cmp(&rank(b)))
        .then(qa.cmp(qb))
        .then(a.run_id.cmp(&b.run_id))
}

/// The queued runs among `runs` in the order the queue pass considers them ([`queue_order`]),
/// each with its place, from 1, among its own repository's queued runs. Which of them starts
/// next still depends on the caps: a run whose repository is full waits whatever its place.
pub fn start_order(runs: &[RunRecord]) -> Vec<(&RunRecord, usize)> {
    start_order_ranked(runs, &HashMap::new())
}

/// [`start_order`] with the ranks a red `main` gives ([`queue_order_ranked`]).
pub fn start_order_ranked<'a>(
    runs: &'a [RunRecord],
    ranks: &HashMap<String, mainhealth::Rank>,
) -> Vec<(&'a RunRecord, usize)> {
    let mut queued: Vec<&RunRecord> = runs
        .iter()
        .filter(|r| r.status == RunStatus::Queued)
        .collect();
    queued.sort_by(|a, b| queue_order_ranked(a, b, ranks));
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    queued
        .into_iter()
        .map(|r| {
            let n = seen.entry(r.repo.as_str()).or_default();
            *n += 1;
            (r, *n)
        })
        .collect()
}

/// How a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    #[default]
    Queued,
    Running,
    NeedsYou,
    Reported,
    Failed,
    Cancelled,
    Interrupted,
    /// The plan's usage limit ended the round; the run continues by itself at `resume_at`.
    Paused,
    /// Settled without a reply: superseded by a later run of its item, its Drafts line ticked,
    /// its report archived, or closed by Jeremy. `closed_reason` says which. Terminal; a reply
    /// still continues it, as it does a reported run.
    Closed,
    /// A second model is reading the run's work ([`review`]); the bridge hands its findings to
    /// the run's session when it answers. Moving, like `running`: nothing to reply to yet.
    Reviewing,
    /// Its report's first line was [`AWAITING_MERGE_PREFIX`]: the only thing left is Jeremy
    /// merging the pull request in `merge_wait`. The watcher reads it every
    /// [`MERGE_CHECK_EVERY_MS`] and resumes the run in its session when it merges. Waits on
    /// Jeremy, like `needs_you`: a reply or a close ends the wait.
    AwaitingMerge,
    /// Only ever a round's outcome, never a run's status: the cloud account's usage limit
    /// refused the round's Job, and the run waits `queued` for the reset ([`CloudLimit`]).
    Held,
}

impl RunStatus {
    pub fn label(self) -> &'static str {
        match self {
            RunStatus::Queued => "queued",
            RunStatus::Running => "running",
            RunStatus::NeedsYou => "needs_you",
            RunStatus::Reported => "reported",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
            RunStatus::Interrupted => "interrupted",
            RunStatus::Paused => "paused",
            RunStatus::Closed => "closed",
            RunStatus::Reviewing => "reviewing",
            RunStatus::AwaitingMerge => "awaiting_merge",
            RunStatus::Held => "held",
        }
    }

    /// What the Inbox front matter's `outcome` says.
    pub fn outcome(self) -> &'static str {
        match self {
            RunStatus::NeedsYou => "needs you",
            RunStatus::AwaitingMerge => "awaiting merge",
            other => other.label(),
        }
    }

    /// Queued, running, waiting on Jeremy, paused for the usage limit or being reviewed: a
    /// second start of the item is refused.
    pub fn is_live(self) -> bool {
        matches!(
            self,
            RunStatus::Queued
                | RunStatus::Running
                | RunStatus::NeedsYou
                | RunStatus::Paused
                | RunStatus::Reviewing
                | RunStatus::AwaitingMerge
        )
    }

    /// Reported, failed, cancelled or closed: done with, unless someone replies.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            RunStatus::Reported | RunStatus::Failed | RunStatus::Cancelled | RunStatus::Closed
        )
    }

    /// Not queued, running or paused (those are refused), nor waiting on Jeremy or cut off
    /// (an archive closes those first): what may carry `archived_at` and leave the list.
    pub fn is_archivable(self) -> bool {
        self.is_terminal()
    }

    /// Needs Jeremy: waiting on him (a question or a merge), cut off, or failed. The list's
    /// `needs_me` count.
    pub fn needs_me(self) -> bool {
        matches!(
            self,
            RunStatus::NeedsYou
                | RunStatus::AwaitingMerge
                | RunStatus::Interrupted
                | RunStatus::Failed
        )
    }

    /// Queued, running, paused or reviewing: the list's `moving` count.
    pub fn is_moving(self) -> bool {
        !self.is_finished()
    }

    /// Waiting on Jeremy (a question or a merge), cut off or failed, with nothing running: what
    /// Jeremy's close may settle. The automatic closes settle these but `awaiting_merge`
    /// ([`settles_without_merge_wait`]).
    pub fn is_settleable(self) -> bool {
        matches!(
            self,
            RunStatus::NeedsYou
                | RunStatus::AwaitingMerge
                | RunStatus::Interrupted
                | RunStatus::Failed
        )
    }

    /// Not queued, not running, not paused (a paused run continues by itself) and not being
    /// reviewed (a reviewed one continues by itself too).
    pub fn is_finished(self) -> bool {
        !matches!(
            self,
            RunStatus::Queued | RunStatus::Running | RunStatus::Paused | RunStatus::Reviewing
        )
    }

    /// Running, waiting on Jeremy, paused or being reviewed: what a strand's `runs_active`
    /// counts.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            RunStatus::Running
                | RunStatus::NeedsYou
                | RunStatus::AwaitingMerge
                | RunStatus::Paused
                | RunStatus::Reviewing
        )
    }
}

/// One round: the first run of the prompt, or one reply.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Round {
    pub n: u32,
    /// The reply text; `None` for round 1, which runs `prompt.md`.
    pub text: Option<String>,
    pub queued_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// The Inbox report's path under the notes directory, once written.
    pub report_path: Option<String>,
    pub outcome: Option<RunStatus>,
    /// Where this round's events start in `stream.jsonl`.
    #[serde(default)]
    pub stream_offset: u64,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub cancel_requested_at: Option<String>,
    /// The push and the agent turn for this round's report were sent.
    #[serde(default)]
    pub notified: bool,
    /// Who queued the round when no person did: [`AUTO_LIMIT`] or [`AUTO_RESTART`].
    #[serde(default)]
    pub auto: Option<String>,
    /// The cloud pool the round's Job ran on (DJ55), set when a cloud slot takes it; the last
    /// one when a hold or a credential sent it to another. Absent on a Studio round and on a
    /// cloud round from before pools, which ran on `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// Who authored the round (DJ57), set when it starts: an `any` run picks its author again
    /// at every round ([`author::round_author`]). Absent on a round from before 0.243.0, and on
    /// one that never started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<author::Author>,
    /// Why the round's author is not the previous round's (or, for a first round on an overflow
    /// agent, why it overflowed): `Claude free again`, or what held Claude. Absent when the
    /// author did not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_reason: Option<String>,
    /// What kind of cloud Job the round was when a cloud slot took it (DJ74): the run's first,
    /// a round finishing work on an open pull request, another reply, or a capped Job's
    /// continuation. Recorded while a pool is `land_rounds_only`; absent on a Studio round and
    /// on one from before 0.262.0. With [`Round::queued_at`], [`Round::started_at`] and
    /// [`Round::pool`], what `devjob_list`'s pool trial counts ([`pool_trial`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CloudJobKind>,
    /// The round's earlier cloud Jobs, oldest first (DJ74): each attempt a usage limit hold, a
    /// failed credential or a struck image sent back to the queue, kept when a slot takes the
    /// round again so the trial counts every Job on the pool it ran on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<JobAttempt>,
    /// A land round that stopped unmerged with work too big for one (DJ76): why
    /// ([`land::over_budget_reason`] or [`land::ASKED_REASON`]). The round after it is a normal
    /// round ([`land::AUTO_HANDOFF`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_off: Option<String>,
    /// When the watcher stopped a Studio land round at its agent budget (DJ76): SIGTERM then,
    /// SIGKILL after [`CANCEL_GRACE_MS`], as a cancel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_stopped_at: Option<String>,
    /// A land round's agent budget in minutes, stamped when the land sweep queues it (DJ76):
    /// `[devjob] land_round_agent_minutes` then. A land round without it (queued by a bridge
    /// from before the budget) keeps the run's own limit ([`land::land_budget`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_budget_minutes: Option<u64>,
    /// What the round's prompt was told of its repository's red `main` when it started (DJ77,
    /// [`mainhealth::MainHealth::sentence`]): appended to the text the agent is given. Absent
    /// while `main` is green.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_red_note: Option<String>,
}

/// One earlier cloud Job of a round ([`Round::attempts`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobAttempt {
    pub pool: Option<String>,
    pub kind: Option<CloudJobKind>,
    /// When this attempt was queued: the round's `queued_at`, or the previous attempt's end.
    pub queued_at: String,
    pub started_at: String,
    pub finished_at: String,
}

impl Round {
    /// When the round's current cloud Job was queued: its `queued_at`, or, for a retry, when the
    /// previous attempt ended and sent it back to the queue.
    pub fn attempt_queued_at(&self) -> String {
        self.attempts
            .last()
            .map_or_else(|| self.queued_at.clone(), |a| a.finished_at.clone())
    }

    /// Keep the round's current cloud Job, if it had one, as an earlier attempt ending at its
    /// `finished_at`, else at `now` (DJ74): a slot is taking the round again.
    fn keep_attempt(&mut self, now: &str) {
        let (Some(started), Some(_)) = (self.started_at.clone(), self.pool.as_ref()) else {
            return;
        };
        self.attempts.push(JobAttempt {
            pool: self.pool.clone(),
            kind: self.kind,
            queued_at: self.attempt_queued_at(),
            started_at: started,
            finished_at: self.finished_at.clone().unwrap_or_else(|| now.to_string()),
        });
    }
}

/// [`Round::kind`] (DJ74).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudJobKind {
    /// The run's first round: a new run.
    New,
    /// A later round of a run with an open pull request ([`RunRecord::is_pull_round`]): what a
    /// `land_rounds_only` pool takes.
    Round,
    /// Any other later round: a reply to a run with no open pull request.
    Reply,
    /// A capped Job's continuation: the same round going on as the next Job of its chain, on
    /// the same pool, never queued.
    Continuation,
}

/// Where a run's start turn stands ([`RunRecord::start_turn`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartTurn {
    /// Not sent yet: it goes when the run's first round starts.
    Due,
    /// Sent, or never to be sent for this run.
    Sent,
}

/// What cleanup did to a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cleanup {
    /// True while nothing of the run has been removed.
    #[serde(default = "yes")]
    pub kept: bool,
    pub artifacts_removed: Option<String>,
    pub worktree_removed: Option<String>,
    /// The push before a paused run's worktree goes.
    pub worktree_warned: Option<String>,
    /// The push before a finished run's `extra/` goes, a day before `keep_days` is up. Left out
    /// of the JSON until set, so the app's wire fixtures do not move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_warned: Option<String>,
    pub stream_gzipped: Option<String>,
    /// The branch was seen on origin once, so its absence later means it was deleted.
    #[serde(default)]
    pub branch_seen_on_origin: bool,
    /// Where the last removal saved work that existed nowhere else before it removed a worktree
    /// (`jesse/<branch>-wip`, or `refs/jesse/saved/...` in a local repository). Left out of the
    /// JSON until set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_ref: Option<String>,
    /// The bytes of build output (`target*`, `tmp/`, cargo build folders) removed when the run's
    /// rounds stopped, summed over every round ([`disk::stop_build_output`]). Left out of the
    /// JSON until set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_freed_bytes: Option<u64>,
}

fn yes() -> bool {
    true
}

/// `run.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_id: String,
    pub strand: Option<String>,
    pub item_id: Option<String>,
    /// The draft the prompt came from, under the notes directory.
    pub prompt_path: Option<String>,
    pub item_text: Option<String>,
    pub repo: String,
    pub branch: String,
    pub default_branch: Option<String>,
    pub base_sha: Option<String>,
    pub session_id: Option<String>,
    /// `app`, `turn` or `schedule:<id>`.
    pub origin: String,
    pub status: RunStatus,
    /// Why a queued run is not running: `slot`, `repo <owner/name>`, `disk`, `limit`.
    pub waiting_for: Option<String>,
    pub created_at: String,
    /// When the current wait in the queue began: the order queued runs start in.
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub last_event_at: Option<String>,
    pub stalled_since: Option<String>,
    #[serde(default)]
    pub rounds: Vec<Round>,
    pub desk_command: Option<String>,
    #[serde(default)]
    pub derived_data: Vec<String>,
    pub disk_bytes: Option<u64>,
    #[serde(default)]
    pub cleanup: Cleanup,
    /// The model the draft asked for (`devjob-model`).
    pub model: Option<String>,
    /// The `claude` the runner runs, resolved at creation.
    pub claude: String,
    pub permission_mode: String,
    /// The strand turn that says the run started (DJ58): `due` from creation for a strand
    /// item's run, `sent` once its first round has started and the turn went out. Absent on a run
    /// with no strand item, and on a record from before 0.245.0 until it next starts
    /// ([`settle_start_turn`]). Bookkeeping only: the routes leave it out ([`run_json`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_turn: Option<StartTurn>,
    /// The run's launchd label, set when its round is started.
    pub label: Option<String>,
    /// The agent's process group, while it runs.
    pub pgid: Option<i32>,
    /// The one "waiting for disk" push was sent for this wait.
    #[serde(default)]
    pub disk_pushed: bool,
    /// Why the run could not start, when it could not.
    pub error: Option<String>,
    /// While `paused`: when the watcher queues the next round.
    #[serde(default)]
    pub resume_at: Option<String>,
    /// The one push for this usage limit pause was sent; cleared once a round gets past it.
    #[serde(default)]
    pub limit_pushed: bool,
    /// The one automatic round after an interruption was queued; cleared when a round completes.
    #[serde(default)]
    pub restart_resumed: bool,
    /// The repository's `env_file` at creation: its path only, never its contents.
    #[serde(default)]
    pub env_file: Option<String>,
    /// Why the run was closed: `superseded by <run_id>`, `item ticked`, `report archived`, or
    /// what Jeremy gave. Only while `closed`; absent from records written before 0.200.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_reason: Option<String>,
    /// When the run was closed (RFC 3339). Only while `closed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    /// When the run left the runs list (RFC 3339): archived by Jeremy or by the watcher. A flag
    /// only: the run's directory, log and reports stay where they are. Absent from records
    /// written before 0.204.0, and after an unarchive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    /// Why it was archived: [`ARCHIVED_BY_JEREMY`], [`ARCHIVED_ITEM_TICKED`],
    /// [`ARCHIVED_REPORT_ARCHIVED`] or [`ARCHIVED_AGED`]. Set exactly with `archived_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_reason: Option<String>,
    /// A REVIEWED run's first reviewer: a registry id, from the start's `reviewer`, the
    /// draft's `devjob-reviewer:` or `[hostrun] default_reviewers`. Its implementing round is
    /// reviewed once before Jeremy hears of it. Every reviewer is in `reviewers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    /// Every reviewer's label when the run was started, joined with ` + ` (`Codex + GLM 5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_label: Option<String>,
    /// Every reviewer, in order (since 0.213.0; before it, `reviewer` alone).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewers: Vec<String>,
    /// Each reviewer's own label, beside `reviewers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewer_labels: Vec<String>,
    /// Where the reviewers came from: [`review::SOURCE_EXPLICIT`] (the start or the draft),
    /// [`review::SOURCE_DEFAULT`], [`review::SOURCE_FALLBACK`] (the defaults applied and a
    /// fallback replaced at least one) or [`review::SOURCE_NONE`]. Absent before 0.213.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewers_source: Option<String>,
    /// Default reviewers that could not review when the run was started, and why: the run went
    /// on without them, and its final report's first line says so.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewers_skipped: Vec<review::Skipped>,
    /// Default reviewers that were down, at the start, at review time or for a `devjob_review`
    /// that named none, and the fallback that reviewed in each one's place. `reviewers` holds
    /// the ids actually used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub substituted: Vec<review::Substitution>,
    /// What the start asked the reviewer to look at most closely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_focus: Option<String>,
    /// Every review of the run, oldest first ([`review::Review`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<Review>,
    /// How soon the run wants a slot while queued ([`Priority`]). Written only when not
    /// `normal`, so a record from before 0.217.0 (no field) reads as `normal` and an all
    /// `normal` record is byte for byte what it was.
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
    /// Every change of `priority` while queued (`devjob_priority`), oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priority_changes: Vec<PriorityChange>,
    /// The pull request an `awaiting_merge` run waits on, and how the watch stands; kept, with
    /// `ended`, once the wait is over. Absent on every run that never waited (and on records
    /// before 0.218.0), so their JSON is byte for byte what it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_wait: Option<MergeWait>,
    /// Where the run may execute ([`RunHost`]). Written only when not the Studio, so every
    /// record before 0.226.0 reads as a Studio run and a Studio record is byte for byte what it
    /// was.
    #[serde(default, skip_serializing_if = "RunHost::is_studio")]
    pub host: RunHost,
    /// The cloud half of a run that may execute on kc1 ([`CloudPart`]): what the start asked,
    /// and once a cloud slot took it, its Jobs. Absent on every Studio run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<CloudPart>,
    /// Every message Jeremy sent the run while it was running ([`mailbox`]), oldest first.
    /// Absent until the first one, so a run never messaged is byte for byte what it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<RunMessage>,
    /// Every save of the run's work that existed only on this machine, oldest first: when a
    /// round stops, and before a cleanup removes a worktree ([`git::save_work`]). Continue
    /// restores from the newest when the worktree is gone. Absent until the first one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_refs: Vec<git::SavedRef>,
    /// The agent's own [`disk::CARGO_TARGET_DIR_ENV`] and [`disk::TMPDIR_ENV`], when the draft's
    /// front matter names them: they replace the run's `<run dir>/target` and `<run dir>/tmp`
    /// ([`runner::build_dirs`]). Absent when the draft names neither.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_env: BTreeMap<String, String>,
    /// Jeremy overrode pacing for this run's next start ([`pace`]): a reply on a run pacing
    /// held, or a start with `again`. Cleared once the run starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pace_override: bool,
    /// What the start or the draft's `devjob-agent:` asked to author the run
    /// ([`author::AgentChoice`]). Absent is `any`, the default, so a record from before 0.238.0
    /// reads as it always behaved until its first start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<author::AgentChoice>,
    /// Who authors the run ([`author::Author`]): its latest round's. Fixed for a run asked for
    /// an agent by name; picked again at every round of an `any` run (DJ57). Written only when
    /// not Claude; a run that has started with none is Claude's ([`RunRecord::author`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<author::Author>,
    /// What the runner starts a Codex or Kimi author with. Never a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_launch: Option<author::AuthorLaunch>,
    /// Why an `any` run is on an overflow agent: what held Claude when that agent took its
    /// round. Cleared when the run returns to Claude.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow: Option<String>,
    /// Jeremy's reply to a run whose start review had not landed yet (still running, retrying,
    /// or blocked): held here, never run, and sent first in the one round that hands the
    /// review's findings off ([`HostRuns::reply_to`]). Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_reply: Option<String>,
    /// Whether the run merges its own pull request, decided once when it is created
    /// ([`review::decide_merges`]): the review round says "merge now" or "do not merge" by it
    /// ([`review::handoff_finish`]). A Studio record from before 0.244.0 has no field: the bridge
    /// decides it once when it starts ([`HostRuns::decide_old_merges`]), by the same rules and
    /// from what the record still holds, and writes it back. Until then it reads as no.
    #[serde(default)]
    pub merges: bool,
    /// The land sweep's state for a run that merges its own pull request and ended with it
    /// still open ([`land`], DJ64): the pull request, the automatic land rounds used, and the
    /// last check. Absent on every run the sweep never looked at, so older records read and
    /// serialize unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<attention::Attention>,
    /// The checks a red `main` holds this run on (DJ77, [`mainhealth`]): its round reported
    /// [`mainhealth::BLOCKED_PREFIX`], and its next round waits `queued` (`waiting_for`
    /// `main red <repo>`) until `main` is green on them. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_red: Option<MainRedHold>,
}

/// Why and since when a red `main` holds a run ([`RunRecord::main_red`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainRedHold {
    /// The checks (or tests) it waits on.
    pub checks: Vec<String>,
    /// When it began waiting (RFC 3339).
    pub since: String,
}

/// One message to a running run ([`RunRecord::messages`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMessage {
    pub id: String,
    pub text: String,
    /// When it was queued (RFC 3339).
    pub queued_at: String,
    /// When the agent got it: the hook's marker (the Studio) or its log line (the cloud), or
    /// when the round it was carried into started. Absent while it waits.
    #[serde(default)]
    pub delivered_at: Option<String>,
    /// How it reaches the agent: [`mailbox::CHANNEL_TOOL_CALL`] (the hook, after the current
    /// tool call) or [`mailbox::CHANNEL_NEXT_ROUND`] (the head of the next round's text).
    pub channel: String,
    /// The round that was running when it was sent.
    #[serde(default)]
    pub round: u32,
    /// The round whose text it was put at the head of, when the hook never delivered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried_to_round: Option<u32>,
    /// The bridge's own message to merge the run's base ([`mergebase`]), not one of Jeremy's.
    /// One the hook never delivered is not repeated: every round starts with the merge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge_base: bool,
}

impl RunMessage {
    /// Not delivered and not yet carried into a round.
    pub fn waiting(&self) -> bool {
        self.delivered_at.is_none() && self.carried_to_round.is_none()
    }

    /// The mailbox file's name ([`mailbox::file_name`]).
    pub fn file_name(&self) -> String {
        mailbox::file_name(ms_of(&self.queued_at).unwrap_or(0), &self.id)
    }

    /// The mailbox file's body.
    pub fn mail(&self) -> mailbox::MailMessage {
        mailbox::MailMessage {
            id: self.id.clone(),
            text: self.text.clone(),
            queued_at: self.queued_at.clone(),
            from_bridge: self.merge_base,
        }
    }
}

/// Where a run may execute: the Studio (the default), the cloud (`host: "cloud"`), or either,
/// whichever slot frees first (a draft's `devjob-host: any`). One queue serves all three
/// ([`queue_order`]): a Studio slot takes the first queued run that allows the Studio, a cloud
/// slot the first that allows the cloud ([`HostRuns::take_for_cloud`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunHost {
    #[default]
    Studio,
    Cloud,
    Any,
}

impl RunHost {
    pub fn is_studio(&self) -> bool {
        *self == RunHost::Studio
    }

    /// Whether a Studio slot may start the run.
    pub fn allows_studio(self) -> bool {
        self != RunHost::Cloud
    }
}

/// What the run's cloud half holds ([`RunRecord::cloud`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudPart {
    /// The start's `merge`; `None` defers to the draft's `devjob-merge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<bool>,
    /// The start's `agent`; `None` is the bridge's default agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_command: Option<String>,
    /// The start's `timeout_minutes`, as asked; the cloud's cap applies when its Job is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_minutes: Option<u64>,
    /// When a cloud slot took the run (RFC 3339): from then on the run is on the cloud and the
    /// Studio's own passes leave it alone ([`RunRecord::on_cloud`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_at: Option<String>,
    /// The Job the run executes as now: its first, or the newest link of its continuation chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_name: Option<String>,
    /// Every Job the run executed as, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<String>,
    /// While the run is held for the cloud account's Claude usage limit ([`CloudLimit`]):
    /// absent otherwise, so every other record is byte for byte what it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<CloudLimit>,
    /// The Jobs the usage limit refused, oldest first. Kept out of `jobs`, so the attempt
    /// after the hold is the Job a fresh launch of the same round would be.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limit_refused: Vec<String>,
    /// The Jobs whose overflow agent's cloud credential failed before the agent ran (DJ45),
    /// oldest first: the run went back to the queue for the next overflow agent, or to wait.
    /// Kept out of `jobs` as `limit_refused` is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credential_refused: Vec<String>,
    /// Each time a Job of the run reported its author's cloud credential failed (DJ45): which
    /// agent and when. On the record, so the agent stays out of cloud overflow for
    /// `credential_retry_minutes` across a bridge restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credential_failures: Vec<CredentialFailure>,
    /// The run's reviewers as they were before a cloud slot fixed an overflow author, which
    /// may have stood one down: put back when that author's credential fails before it ran, so
    /// the next author is judged against the reviewers the run asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewers_before_author: Option<ReviewerSnapshot>,
    /// The cloud pool the run's Job runs on now, or ran on last (DJ55). Absent on a record from
    /// before pools, which ran on `main` ([`RunRecord::cloud_pool`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// `host: "cloud:<pool>"`: the one pool the run may go to. Absent: any pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_pool: Option<String>,
    /// The usage limit holds this run left behind when another pool took it while held
    /// (DJ55): the pool that held it stays held until its reset, across a restart too
    /// ([`HostRuns::cloud_pool_held`]). Cleared when that pool's hold lifts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_holds: Vec<PoolHold>,
    /// The Jobs that struck a newly promoted dev-agent image (DJ61), oldest first: the run went
    /// back to the queue, unreported. Kept out of `jobs` as `limit_refused` is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_struck: Vec<String>,
    /// The dev-agent image the run's newest Job runs (DJ61): `<repository>@sha256:<digest>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The dev-agent image each of the run's Jobs ran, by Job name (DJ61).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub job_images: BTreeMap<String, String>,
    /// The model the run's newest Job was given as `MODEL` (DJ72,
    /// [`crate::devjob::cloud::cloud_job_model`]): the run's own, or its pool's
    /// `[devjob.cloud] model` for a Claude Job. `None` before its first Job, and for a Codex or
    /// Kimi Job, whose model is its author's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_model: Option<String>,
    /// The pull request the last Job to end a round reported, or none (DJ74): with
    /// [`RunRecord::landing`], what says the run has an open pull request
    /// ([`RunRecord::open_pull`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<String>,
}

/// One pool's state for `devjob_list` ([`HostRuns::cloud_pool_states`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudPoolState {
    pub held: bool,
    pub resume_at: Option<String>,
    /// Queued runs pinned to the pool (`host: "cloud:<pool>"`).
    pub pinned_waiting: usize,
}

/// A pool's usage limit hold a run carried away from it ([`CloudPart::left_holds`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolHold {
    pub pool: String,
    /// The pool's reset: the held run's `resume_at`.
    pub until: String,
}

/// One failed cloud credential ([`CloudPart::credential_failures`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialFailure {
    pub agent: author::Author,
    /// When it was reported (RFC 3339).
    pub at: String,
    /// The pool whose Secret failed (DJ55): the agent sits out that pool alone. Absent is
    /// `main`, and every failure from before pools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
}

/// A run's reviewers, as [`CloudPart::reviewers_before_author`] keeps them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewerSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewer_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewers_source: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewers_skipped: Vec<review::Skipped>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub substituted: Vec<review::Substitution>,
}

impl ReviewerSnapshot {
    fn of(r: &RunRecord) -> ReviewerSnapshot {
        ReviewerSnapshot {
            reviewer: r.reviewer.clone(),
            reviewer_label: r.reviewer_label.clone(),
            reviewers: r.reviewers.clone(),
            reviewer_labels: r.reviewer_labels.clone(),
            reviewers_source: r.reviewers_source.clone(),
            reviewers_skipped: r.reviewers_skipped.clone(),
            substituted: r.substituted.clone(),
        }
    }

    fn restore(self, r: &mut RunRecord) {
        r.reviewer = self.reviewer;
        r.reviewer_label = self.reviewer_label;
        r.reviewers = self.reviewers;
        r.reviewer_labels = self.reviewer_labels;
        r.reviewers_source = self.reviewers_source;
        r.reviewers_skipped = self.reviewers_skipped;
        r.substituted = self.substituted;
    }
}

/// Until when author `a` sits out cloud overflow: the latest credential failure any run
/// recorded for it, plus `retry_ms`. `None` when no run recorded one.
fn cloud_down_until(
    runs: &[(PathBuf, RunRecord)],
    a: author::Author,
    retry_ms: u64,
    pool: &str,
) -> Option<u64> {
    runs.iter()
        .filter_map(|(_, r)| r.cloud.as_ref())
        .flat_map(|c| c.credential_failures.iter())
        .filter(|f| f.agent == a && pool_name(&f.pool) == pool)
        .filter_map(|f| ms_opt(&Some(f.at.clone())))
        .max()
        .map(|t| t.saturating_add(retry_ms))
}

/// A cloud run held for the cloud account's Claude usage limit (DJ42): its Job's agent was
/// refused by the account's session, weekly, per model or spend limit, so the run went back to
/// waiting for a cloud slot (`queued`, `waiting_for` [`WAITING_CLOUD_LIMIT`], `resume_at` the
/// reset) instead of failing. The cloud's hold is on while any run is held
/// ([`RunRecord::holds_cloud`]); it is the cloud's alone, apart from the Studio's own `paused`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudLimit {
    /// When the limit first refused the run (RFC 3339).
    pub since: String,
    /// The run was released as the hold's probe: its Job finds out whether the limit passed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub probe: bool,
    /// When the probe's agent was first seen running (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_seen_at: Option<String>,
    /// A reply released the run (the limit was raised): it is the next probe, ahead of every
    /// other held run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub released: bool,
    /// The pool whose account refused it (DJ55): only that pool is held. Absent is `main`, so
    /// a hold from before pools, and every hold on a bridge with one pool, reads as it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
}

/// One cloud pool as the run queue knows it (DJ55): enough to place a run and to name the pool
/// in a message. [`HostRuns::set_cloud_pools`] gives the list, `main` first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudPoolInfo {
    pub name: String,
    pub namespace: String,
    pub secret: String,
    /// `land_rounds_only` (DJ74): a slot of this pool takes only a run's round that
    /// [`RunRecord::is_pull_round`].
    pub land_rounds_only: bool,
}

impl Default for CloudPoolInfo {
    fn default() -> Self {
        CloudPoolInfo {
            name: crate::devjob::cloud::MAIN_POOL.to_string(),
            namespace: crate::devjob::cloud::DEFAULT_NAMESPACE.to_string(),
            secret: crate::devjob::cloud::DEFAULT_SECRET.to_string(),
            land_rounds_only: false,
        }
    }
}

/// `pool` as a record stores it: `None` for `main`, so a bridge with one pool writes what it
/// always wrote.
fn stored_pool(pool: &str) -> Option<String> {
    (pool != crate::devjob::cloud::MAIN_POOL).then(|| pool.to_string())
}

/// The pool a stored value names: `main` when absent.
fn pool_name(stored: &Option<String>) -> &str {
    stored.as_deref().unwrap_or(crate::devjob::cloud::MAIN_POOL)
}

/// Why a queued cloud run waits while the cloud's usage limit hold is on.
pub const WAITING_CLOUD_LIMIT: &str = "cloud limit";
/// A probe whose agent has been running this long got past the usage limit: a refusal ends the
/// agent seconds after it starts.
pub const CLOUD_PROBE_PAST_MS: u64 = 5 * 60 * 1000;
/// The push the first run held for the cloud's usage limit sends, once for the whole pause.
pub const CLOUD_PAUSED_TITLE: &str = "Cloud paused";

/// The title of the one push a pool's hold sends: [`CLOUD_PAUSED_TITLE`] for `main`, as it
/// always was, else `Cloud pool <name> paused`.
pub fn cloud_paused_title(pool: &str) -> String {
    if pool == crate::devjob::cloud::MAIN_POOL {
        CLOUD_PAUSED_TITLE.to_string()
    } else {
        format!("Cloud pool {pool} paused")
    }
}

/// The body of the one "Cloud paused" push: `<n> cloud run(s) held for the Claude usage limit
/// until <local time>`.
pub fn cloud_paused_body(held: usize, until_ms: u64, now: u64) -> String {
    format!(
        "{held} cloud run(s) held for the Claude usage limit until {}",
        local_clock(until_ms, now)
    )
}

/// Why a queued cloud run waits while no dev-agent image has passed its first smoke (DJ61).
pub const WAITING_IMAGE_SMOKE: &str = "image smoke";

/// What [`HostRuns::cloud_held`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudHeld {
    /// The run, held.
    pub record: RunRecord,
    /// The hold began with this run: the one push is due.
    pub first: bool,
    /// How many runs the hold holds now.
    pub held: usize,
    /// When the hold's probe may start (epoch milliseconds).
    pub until_ms: u64,
    /// The pool whose account refused it, the one pool held (DJ55).
    pub pool: String,
}

/// The automatic round a cloud run gets when its Job hit its time limit and continues from its
/// checkpoint as a new Job ([`HostRuns::cloud_ended`]).
pub const AUTO_CONTINUATION: &str = "continuation";

/// Why a queued cloud run waits: for a free cloud slot ([`HostRuns::take_for_cloud`]).
pub const WAITING_CLOUD: &str = "cloud";

/// What an `awaiting_merge` run waits on ([`RunRecord::merge_wait`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeWait {
    /// `https://github.com/<owner>/<repo>/pull/<number>`.
    pub url: String,
    pub owner: String,
    pub repo: String,
    pub number: u64,
    /// The pull request's title, once GitHub answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// When the wait began (RFC 3339).
    #[serde(default)]
    pub since: String,
    /// When the watcher last asked GitHub, answered or not.
    #[serde(default)]
    pub last_check_at: Option<String>,
    /// When the last "Merge needed" push went out.
    #[serde(default)]
    pub last_push_at: Option<String>,
    /// How the wait ended: `merged at <time> as <sha>`, `<url> was closed without merging`,
    /// [`MERGE_WAIT_ANSWERED`] or `closed (<reason>)`. Absent while it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
}

impl MergeWait {
    /// `owner/repo#number`: what stands for the title until GitHub gives one.
    pub fn short(&self) -> String {
        format!("{}/{}#{}", self.owner, self.repo, self.number)
    }

    /// End the wait, once: a later end does not overwrite the first.
    fn end(&mut self, how: &str, at: &str) {
        if self.ended.is_none() {
            self.ended = Some(how.to_string());
            self.ended_at = Some(at.to_string());
        }
    }
}

/// The pull request an `AWAITING MERGE:` first line names: the first `https://github.com/<owner>/
/// <repo>/pull/<number>` on that line, canonical. `None` when the report does not start with the
/// prefix or the line names no such URL (the run is then `needs_you`).
pub fn awaiting_merge_pull(report: &str) -> Option<MergeWait> {
    let line = first_line(report);
    let rest = line.strip_prefix(AWAITING_MERGE_PREFIX)?;
    // A copied link may carry a query or a fragment (`?diff=split`, `#issuecomment-1`) after
    // the number: it still names the pull request.
    let rest = rest.replace(['?', '#'], " ");
    let url = pull_request_url(&rest)?;
    let parts: Vec<&str> = url["https://github.com/".len()..].split('/').collect();
    let (owner, repo) = (parts.first()?, parts.get(1)?);
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !ok(owner) || !ok(repo) {
        return None;
    }
    Some(MergeWait {
        owner: owner.to_string(),
        repo: repo.to_string(),
        number: parts.get(3)?.parse().ok()?,
        url,
        ..MergeWait::default()
    })
}

/// The one message an `awaiting_merge` run is resumed with once its pull request merged.
pub fn merged_text(url: &str, merged_at: &str, sha: &str) -> String {
    format!(
        "Jeremy merged {url} {}. Continue from the next step.",
        merged_facts(merged_at, sha)
    )
}

/// Whether the run already knows of this merge of `w`'s pull request, so resuming it with
/// [`merged_text`] would tell it nothing: the pull request merged at or before the round that set
/// the wait ended ([`MergeWait::since`]), so that round saw it (it merged it itself, or it was
/// resumed for it already), or an earlier merge round of this run carried this very message.
///
/// DJ63, run B478e (2026-12-08): its round merged its own pull request and still reported
/// `AWAITING MERGE:`; the watch, which resumed on any merged pull request, sent "Jeremy merged
/// ... Continue from the next step.", the resume round restated the wait, and rounds 3 to 9
/// repeated it. The check reads the merge time and the resumes already sent, not the report's
/// wording: agents are not asked to report differently, and a wait restated in any words is
/// settled the same way.
fn merge_already_known(r: &RunRecord, w: &MergeWait, merged_at: &str, sha: &str) -> bool {
    let time = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
    if let (Some(m), Some(end)) = (time(merged_at), time(&w.since)) {
        if m <= end {
            return true;
        }
    }
    // The message may sit among others in the round's text: messages carried to the round go
    // ahead of it, and a restoration note or the review hold after it.
    let text = merged_text(&w.url, merged_at, sha);
    r.rounds.iter().any(|x| {
        x.auto.as_deref() == Some(AUTO_MERGE)
            && x.text.as_deref().is_some_and(|t| t.contains(&text))
    })
}

/// What one merged check of a waiting run came to ([`HostRuns::check_merge`]).
enum MergeStep {
    /// The run no longer waits on that pull request: nothing to do.
    Gone,
    /// Its next round was queued with [`merged_text`].
    Resumed,
    /// It already knew of the merge and is `reported` ([`merge_already_known`]): the push to
    /// send, and the round's Inbox report to restate.
    Settled {
        body: String,
        report_path: Option<String>,
    },
}

/// An Inbox report with its front matter's `outcome:` line saying `status`. `None` when the
/// text has no front matter with that line, or it already says so.
pub fn with_outcome(text: &str, status: RunStatus) -> Option<String> {
    let body = text.strip_prefix("---\n")?;
    let end = body.find("\n---\n")?;
    let front = &body[..end];
    let line = format!("outcome: {}", status.outcome());
    let mut found = false;
    let mut changed = false;
    let lines: Vec<String> = front
        .split('\n')
        .map(|l| {
            if !found && l.starts_with("outcome:") {
                found = true;
                changed = l != line;
                line.clone()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !changed {
        return None;
    }
    Some(format!("---\n{}{}", lines.join("\n"), &body[end..]))
}

/// Whether the run still waits on the merge of `url`.
fn still_waiting(r: &RunRecord, url: &str) -> bool {
    r.status == RunStatus::AwaitingMerge && r.merge_wait.as_ref().is_some_and(|x| x.url == url)
}

/// `at <merged_at UTC> as <merge commit SHA>`.
fn merged_facts(merged_at: &str, sha: &str) -> String {
    let at = chrono::DateTime::parse_from_rfc3339(merged_at)
        .map(|d| {
            d.with_timezone(&chrono::Utc)
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string()
        })
        .unwrap_or_else(|_| merged_at.to_string());
    format!("at {at} as {sha}")
}

/// `<run_id> (<strand ID>)`, or `<run_id>` for a run of no strand item.
fn run_and_item(rec: &RunRecord) -> String {
    match &rec.item_id {
        Some(id) => format!("{} ({id})", rec.run_id),
        None => rec.run_id.clone(),
    }
}

/// The "Merge needed" push's body: `<run_id> (<strand ID>): <title>`, then the URL.
pub fn merge_push_body(rec: &RunRecord, w: &MergeWait) -> String {
    format!(
        "{}: {}\n{}",
        run_and_item(rec),
        w.title.clone().unwrap_or_else(|| w.short()),
        w.url
    )
}

impl RunRecord {
    /// Who authors the run: its recorded author, else Claude ([`RunRecord::author`]).
    pub fn author(&self) -> author::Author {
        self.author.unwrap_or(author::Author::Claude)
    }

    /// What the run asked to author it: [`RunRecord::agent`], else, for a cloud run recorded
    /// before 0.239.0, the cloud start's own `agent` when it is one the Studio knows too.
    pub fn agent_choice(&self) -> Option<author::AgentChoice> {
        self.agent.or_else(|| {
            self.cloud
                .as_ref()
                .and_then(|c| c.agent.as_deref())
                .and_then(|a| author::AgentChoice::parse(a).ok())
                .filter(|a| *a != author::AgentChoice::Any)
        })
    }

    /// Whether the run does not wait on Claude's account now: it runs Gemini, it was asked for
    /// Codex or Kimi by name, or it is an `any` run whose round runs on Codex or Kimi now. Only
    /// a Claude round waits on Claude (DJ44), in the cloud as on the Studio (DJ45); a queued
    /// `any` run picks its round's author when it starts (DJ57), so it may wait on Claude.
    pub fn claude_free(&self) -> bool {
        self.cloud_gemini()
            || match self.pinned_author() {
                Some(a) => a != author::Author::Claude,
                None => {
                    self.status == RunStatus::Running && self.author() != author::Author::Claude
                }
            }
    }

    /// The author the run was asked for by name (`claude`, `codex` or `kimi`): it never
    /// changes. `None` for an `any` run, whose author is picked again at every round (DJ57).
    pub fn pinned_author(&self) -> Option<author::Author> {
        self.agent_choice().and_then(author::AgentChoice::fixed)
    }

    /// Whether a cloud run runs Gemini, the cloud's own agent: no [`author::Author`] is.
    pub fn cloud_gemini(&self) -> bool {
        self.cloud
            .as_ref()
            .and_then(|c| c.agent.as_deref())
            .is_some_and(|a| a.trim() == "gemini")
    }

    /// The author once it is fixed: recorded, asked for by name, or Claude's for a run that
    /// has started without one. `None` for an `any` run that has not started yet. A cloud run
    /// has started once a Job of its ran or the usage limit refused one, even when the hold
    /// put it back in the queue; a Job whose overflow credential failed is no start.
    pub fn fixed_author(&self) -> Option<author::Author> {
        let started = self.started_at.is_some()
            || self
                .cloud
                .as_ref()
                .is_some_and(|c| !c.jobs.is_empty() || !c.limit_refused.is_empty());
        self.author
            .or_else(|| self.agent_choice().and_then(author::AgentChoice::fixed))
            .or_else(|| started.then_some(author::Author::Claude))
    }

    /// The model a cloud run's newest Job was given (DJ72, [`CloudPart::job_model`]). `None` for
    /// a Studio run, and before a cloud run's first Job.
    pub fn cloud_job_model(&self) -> Option<String> {
        self.cloud
            .as_ref()
            .filter(|_| self.is_cloud())
            .and_then(|c| c.job_model.clone())
    }

    /// The author's model as served: the recorded slug, else the run's `model`, else, on the
    /// cloud, the model its Job was given (DJ72), else the author's default.
    pub fn author_model(&self) -> Option<String> {
        self.author_launch
            .as_ref()
            .and_then(|l| l.model.clone())
            .or_else(|| {
                (self.author() == author::Author::Claude)
                    .then(|| self.model.clone().or_else(|| self.cloud_job_model()))
                    .flatten()
            })
    }

    /// Who authors the run as `devjob_list` and `devjob_status` serve it: `agent` (what was
    /// asked), `author` and `author_model`. The same for a cloud run as for a Studio run
    /// (DJ45); a Gemini cloud run says `gemini` for both.
    pub fn served_author(&self) -> (Value, Value, Value) {
        if self.cloud_gemini() {
            return (json!("gemini"), json!("gemini"), json!(self.model));
        }
        (
            json!(self.agent_choice().unwrap_or(author::AgentChoice::Any)),
            json!(self.fixed_author()),
            json!(self.author_model()),
        )
    }

    /// Whether a cloud slot has taken the run: its Job, not a Studio runner, executes it.
    pub fn on_cloud(&self) -> bool {
        self.cloud.as_ref().is_some_and(|c| c.taken_at.is_some())
    }

    /// Whether the run is the cloud's: on it, or asked for it alone.
    pub fn is_cloud(&self) -> bool {
        self.on_cloud() || self.host == RunHost::Cloud
    }

    /// The host the routes and the tools name: `cloud` for a cloud run, else `studio`.
    pub fn served_host(&self) -> &'static str {
        if self.is_cloud() {
            "cloud"
        } else {
            "studio"
        }
    }

    /// Whether the run owns the Job `job`, one the usage limit refused included.
    pub fn owns_job(&self, job: &str) -> bool {
        self.cloud.as_ref().is_some_and(|c| {
            c.job_name.as_deref() == Some(job)
                || c.jobs.iter().any(|j| j == job)
                || c.limit_refused.iter().any(|j| j == job)
                || c.credential_refused.iter().any(|j| j == job)
                || c.image_struck.iter().any(|j| j == job)
        })
    }

    /// The run's hold for the cloud's usage limit, while it has one.
    pub fn cloud_limit(&self) -> Option<&CloudLimit> {
        self.cloud.as_ref().and_then(|c| c.limit.as_ref())
    }

    /// Whether the run keeps the cloud's usage limit hold on: held and waiting, or out as the
    /// hold's probe. A held run cancelled meanwhile holds nothing.
    pub fn holds_cloud(&self) -> bool {
        self.cloud_limit().is_some()
            && matches!(self.status, RunStatus::Queued | RunStatus::Running)
    }

    /// Whether the run keeps pool `pool`'s usage limit hold on ([`Self::holds_cloud`]).
    pub fn holds_pool(&self, pool: &str) -> bool {
        self.holds_cloud()
            && self
                .cloud_limit()
                .is_some_and(|l| pool_name(&l.pool) == pool)
    }

    /// The cloud pool the run's Job runs on now, or ran on last (DJ55): `main` for a record
    /// from before pools. `None` for a run no cloud slot has taken.
    pub fn cloud_pool(&self) -> Option<&str> {
        let c = self.cloud.as_ref()?;
        if c.pool.is_some() {
            return c.pool.as_deref();
        }
        let ran = c.taken_at.is_some()
            || !c.jobs.is_empty()
            || !c.limit_refused.is_empty()
            || !c.credential_refused.is_empty();
        ran.then_some(crate::devjob::cloud::MAIN_POOL)
    }

    /// The run's open pull request, as far as its record knows (DJ74): the one the land sweep
    /// watches until it ends ([`Landing::ended`]), the one an `awaiting_merge` run waits on until
    /// that wait ends, or the one the last cloud Job to end a round reported
    /// ([`CloudPart::pull_request`]) while no landing says it merged or closed. GitHub is not
    /// asked.
    pub fn open_pull(&self) -> Option<&str> {
        if let Some(l) = &self.landing {
            return l.ended.is_none().then_some(l.url.as_str());
        }
        if let Some(w) = &self.merge_wait {
            return w.ended.is_none().then_some(w.url.as_str());
        }
        self.cloud.as_ref().and_then(|c| c.pull_request.as_deref())
    }

    /// Whether the run's queued round finishes work on an open pull request (DJ74): a later
    /// round (a land round, a reply, a continuation, a retry of one) of a run with
    /// [`Self::open_pull`]. Never a run's first round. What a `land_rounds_only` pool takes.
    pub fn is_pull_round(&self) -> bool {
        // The normal round a land round handed its work to (DJ76) is not one: it may take
        // hours, and the reserved slot is for landing.
        self.rounds.len() > 1 && self.open_pull().is_some() && !land::handoff_round_live(self)
    }

    /// [`Round::kind`] for the round a cloud slot takes now.
    pub fn cloud_job_kind(&self) -> CloudJobKind {
        if self.rounds.len() <= 1 {
            CloudJobKind::New
        } else if self.is_pull_round() {
            CloudJobKind::Round
        } else {
            CloudJobKind::Reply
        }
    }

    /// Whether a slot of pool `pool` may take the run: it is pinned to no other pool.
    pub fn may_go_to_pool(&self, pool: &str) -> bool {
        self.cloud
            .as_ref()
            .and_then(|c| c.pinned_pool.as_deref())
            .is_none_or(|p| p == pool)
    }

    /// Whether a round that ended `status` starts the run's one review: it is the first round
    /// that pushed work (`has_work`: the run's branch head differs from its base) and it
    /// reported, asked a question or waits for a merge; the run has reviewers; and its own
    /// review has not begun. A round with no work starts nothing: the next one that pushes
    /// starts it. Asked of a Studio round ([`HostRuns::finalize`]) and of a cloud Job's end
    /// ([`HostRuns::cloud_ended`]) alike.
    pub fn starts_review(&self, status: RunStatus, has_work: bool) -> bool {
        has_work
            && matches!(
                status,
                RunStatus::Reported | RunStatus::NeedsYou | RunStatus::AwaitingMerge
            )
            && !self.reviewer_ids().is_empty()
            && !self
                .reviews
                .iter()
                .any(|v| v.origin == review::ORIGIN_START)
    }

    /// Whether the run's start review was handed off: the round that carries its findings is
    /// queued (or answered). Until then every round of a reviewed run is held: it may not merge.
    pub fn start_review_handed_off(&self) -> bool {
        self.reviews
            .iter()
            .any(|v| v.origin == review::ORIGIN_START && v.answer_round.is_some())
    }

    /// Whether every round of the run is held until its review is answered: it has reviewers
    /// and its start review has not been handed off.
    pub fn held_for_review(&self) -> bool {
        !self.reviewer_ids().is_empty() && !self.start_review_handed_off()
    }

    /// Whether a start review of `cycle` failed and its retry policy has not run yet: no retry
    /// recorded and no reason none could be. The bridge stopped between the two, and the next
    /// pass runs it ([`HostRuns::drive_review`]).
    pub fn start_retry_pending(&self, cycle: u32) -> bool {
        self.reviews.iter().any(|v| {
            v.cycle_of() == cycle
                && v.origin == review::ORIGIN_START
                && v.status == ReviewStatus::Failed
                && v.fallback_for.is_none()
                && v.retry_of.is_none()
                && v.retried_by.is_none()
                && v.no_retry.is_none()
        })
    }

    /// The newest start review cycle, while it has not been handed off.
    pub fn open_start_cycle(&self) -> Option<u32> {
        let lead = self
            .reviews
            .iter()
            .rfind(|v| v.origin == review::ORIGIN_START)?;
        let cycle = lead.cycle_of();
        let members = self.reviews.iter().filter(|v| v.cycle_of() == cycle);
        members
            .clone()
            .all(|v| v.answer_round.is_none())
            .then_some(cycle)
    }

    /// The run's implementing round ended at `at` and the run goes `reviewing` with its one
    /// review cycle: one review per reviewer, tagged `A`, `B`, … when there are several. The
    /// round is recorded as finished (as `outcome`, which is reported or awaiting a merge) and
    /// nothing is sent for it.
    fn open_start_review(
        &mut self,
        at: &str,
        code: Option<i32>,
        signal: Option<i32>,
        outcome: RunStatus,
        now: &str,
    ) {
        self.status = RunStatus::Reviewing;
        self.finished_at = Some(at.to_string());
        self.stalled_since = None;
        self.pgid = None;
        self.restart_resumed = false;
        self.limit_pushed = false;
        self.resume_at = None;
        if let Some(cur) = self.round_mut() {
            cur.finished_at = Some(at.to_string());
            cur.outcome = Some(outcome);
            cur.exit_code = code;
            cur.signal = signal;
            // Nothing is sent for this round, ever: its push is the answering round's.
            cur.notified = true;
        }
        self.push_start_cycle(now);
    }

    /// A new start review cycle, running: one review per reviewer of the run, tagged `A`, `B`,
    /// … when there are several. The run's status and rounds are the caller's.
    fn push_start_cycle(&mut self, now: &str) {
        let ids = self.reviewer_ids();
        let first = self.reviews.len() as u32 + 1;
        let many = ids.len() > 1;
        let by_default = self.reviewers_by_default();
        for (i, id) in ids.iter().enumerate() {
            let label = self.reviewer_label_of(i);
            let fallback_for = self.substituted.iter().rfind(|x| &x.to == id).cloned();
            self.reviews.push(Review {
                n: first + i as u32,
                reviewer: id.clone(),
                reviewer_label: label,
                origin: review::ORIGIN_START.into(),
                status: ReviewStatus::Running,
                focus: self.review_focus.clone(),
                auto_reply: true,
                requested_at: now.to_string(),
                cycle: many.then_some(first),
                tag: many.then(|| review::tag_for(i)),
                by_default,
                fallback_for: if by_default { fallback_for } else { None },
                ..Review::default()
            });
        }
    }

    /// The reviews the round `n` answers ([`Review::answers`]) are answered at `at`, with what
    /// the leak check found.
    fn mark_answered(&mut self, n: u32, at: &str, leaks: &[String]) {
        let answering: Vec<usize> = self
            .reviews
            .iter()
            .enumerate()
            .filter(|(_, v)| v.answers(n))
            .map(|(i, _)| i)
            .collect();
        self.mark_answered_at(&answering, at, leaks);
    }

    /// The reviews at `answering` are answered at `at`: one handed off is `answered`, and every
    /// one that ran keeps what the leak check found in the answer.
    fn mark_answered_at(&mut self, answering: &[usize], at: &str, leaks: &[String]) {
        for &i in answering {
            if let Some(v) = self.reviews.get_mut(i) {
                if v.status == ReviewStatus::HandedOff {
                    v.status = ReviewStatus::Answered;
                }
                v.answered_at = Some(at.to_string());
                if !leaks.is_empty() && v.status != ReviewStatus::Failed {
                    v.leaks = leaks.to_vec();
                }
            }
        }
    }

    /// Every reviewer of a reviewed run, in order: `reviewers`, or a 0.211.0 record's one
    /// `reviewer`. Empty for a run that is not reviewed.
    pub fn reviewer_ids(&self) -> Vec<String> {
        if self.reviewers.is_empty() {
            self.reviewer.clone().into_iter().collect()
        } else {
            self.reviewers.clone()
        }
    }

    /// The label of the `i`th reviewer: `reviewer_labels`, or a 0.211.0 record's one label.
    fn reviewer_label_of(&self, i: usize) -> String {
        match self.reviewer_labels.get(i) {
            Some(l) => l.clone(),
            None if self.reviewer_labels.is_empty() && i == 0 => {
                self.reviewer_label.clone().unwrap_or_default()
            }
            None => String::new(),
        }
    }

    /// Whether the run's own reviewers came from `default_reviewers` (a fallback among them).
    pub fn reviewers_by_default(&self) -> bool {
        matches!(
            self.source_of_reviewers(),
            review::SOURCE_DEFAULT | review::SOURCE_FALLBACK
        )
    }

    /// `reviewer`, `reviewer_label`, `reviewers` and `reviewer_labels` with `from` replaced by
    /// `to`, and the substitution recorded ([`RunRecord::substituted`]).
    fn substitute_reviewer(&mut self, sub: &review::Substitution, label: &str) {
        let mut ids = self.reviewer_ids();
        let mut labels: Vec<String> = (0..ids.len()).map(|i| self.reviewer_label_of(i)).collect();
        if let Some(i) = ids.iter().position(|x| x == &sub.from) {
            ids[i] = sub.to.clone();
            labels[i] = label.to_string();
        }
        self.reviewer = ids.first().cloned();
        self.reviewer_label = (!labels.is_empty()).then(|| labels.join(" + "));
        self.reviewers = ids;
        self.reviewer_labels = labels;
        self.substituted.push(sub.clone());
        if self.source_of_reviewers() == review::SOURCE_DEFAULT {
            self.reviewers_source = Some(review::SOURCE_FALLBACK.into());
        }
    }

    /// The reviewer `sk` names taken off the run, and why recorded ([`RunRecord::reviewers_skipped`]).
    fn drop_reviewer(&mut self, sk: review::Skipped) {
        let ids = self.reviewer_ids();
        let mut kept_ids = Vec::new();
        let mut kept_labels = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            if *id != sk.reviewer {
                kept_ids.push(id.clone());
                kept_labels.push(self.reviewer_label_of(i));
            }
        }
        self.reviewer = kept_ids.first().cloned();
        self.reviewer_label = (!kept_labels.is_empty()).then(|| kept_labels.join(" + "));
        self.reviewers = kept_ids;
        self.reviewer_labels = kept_labels;
        self.reviewers_skipped.push(sk);
    }

    /// [`RunRecord::reviewers_source`], or for a record before 0.213.0 what it must have been.
    pub fn source_of_reviewers(&self) -> &str {
        match self.reviewers_source.as_deref() {
            Some(s) => s,
            None if self.reviewer.is_some() => review::SOURCE_EXPLICIT,
            None => review::SOURCE_NONE,
        }
    }

    pub fn round(&self) -> Option<&Round> {
        self.rounds.last()
    }

    pub fn round_mut(&mut self) -> Option<&mut Round> {
        self.rounds.last_mut()
    }

    /// The strand's note slug and the item, when the run is a strand item's.
    pub fn step(&self) -> Option<(&str, &str)> {
        Some((self.strand.as_deref()?, self.item_id.as_deref()?))
    }

    /// Out of the runs list: archived, and in a status an archive accepts. A run a reply has
    /// put back in the queue (or that came back waiting on Jeremy) shows again even though
    /// `archived_at` is still set, so a live run is never hidden.
    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some() && self.status.is_archivable()
    }

    /// When the run's status last changed, for the age rule: when it closed, else when it
    /// finished, else its last event, else its creation.
    pub fn settled_at(&self) -> Option<u64> {
        [&self.closed_at, &self.finished_at]
            .into_iter()
            .filter_map(ms_opt)
            .max()
            .or_else(|| ms_opt(&self.last_event_at))
            .or_else(|| ms_of(&self.created_at))
    }
}

/// Which runs `GET /jesse/runs` serves: `?archived=` absent (the list), `only` or `all`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArchivedMode {
    #[default]
    Hide,
    Only,
    All,
}

impl ArchivedMode {
    pub fn parse(s: Option<&str>) -> Result<ArchivedMode, String> {
        match s {
            None | Some("") | Some("none") => Ok(ArchivedMode::Hide),
            Some("only") => Ok(ArchivedMode::Only),
            Some("all") => Ok(ArchivedMode::All),
            Some(other) => Err(format!("archived is {other:?}; it is only, all or absent")),
        }
    }
}

/// `exit.json`, written by the runner when its agent exits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExitInfo {
    pub round: u32,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub ended_at: String,
}

pub const RUN_JSON: &str = "run.json";
pub const RUN_LOCK: &str = "run.lock";
pub const PROMPT_MD: &str = "prompt.md";
pub const STREAM: &str = "stream.jsonl";
pub const REPORT_MD: &str = "report.md";
pub const RUNNER_LOG: &str = "runner.log";
pub const EXIT_JSON: &str = "exit.json";
pub const JOB_PLIST: &str = "job.plist";
pub const TARGET_DIR: &str = "target";
pub const WORKTREE_DIR: &str = "worktree";
/// The scratch checkout of what a cloud run's answering Job pushed, read for the leak check
/// ([`HostRuns::cloud_report_marks`]) and removed at once.
pub const REVIEW_ANSWER_DIR: &str = "review-answer";
/// The scratch checkout of a cloud run's pushed branch a review cycle reads its range from,
/// in the run's directory, removed as soon as the range is read ([`HostRuns::cycle_range`]).
pub const REVIEW_RANGE_DIR: &str = "review-range";
/// Where a run clones any further repository it needs. Removed with the build artifacts.
pub const EXTRA_DIR: &str = "extra";
/// The prompt as the caller gave it (a draft's `## PROMPT` section or a free prompt), until
/// the first round renders `prompt.md` from it.
pub const SECTION_MD: &str = "section.md";

// ---- THE ENV FILE --------------------------------------------------------------------

/// Whether `k` can name an environment variable.
fn valid_env_key(k: &str) -> bool {
    let mut cs = k.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A repository's `env_file`: `KEY=value` lines; blank lines and `#` comments are skipped, an
/// `export ` prefix is allowed and one pair of matching quotes around a value is removed. An
/// error names the file and a line number, NEVER a value.
pub fn read_env_file(path: &Path) -> Result<Vec<(String, String)>, String> {
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8(b)
            .map_err(|_| format!("the env file {} is not UTF-8", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("the env file {} is missing", path.display()))
        }
        Err(e) => {
            return Err(format!(
                "the env file {} is unreadable: {}",
                path.display(),
                e.kind()
            ))
        }
    };
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let t = t.strip_prefix("export ").map(str::trim_start).unwrap_or(t);
        let Some((k, v)) = t.split_once('=') else {
            return Err(format!(
                "the env file {}: line {} is not KEY=value",
                path.display(),
                i + 1
            ));
        };
        let k = k.trim();
        if !valid_env_key(k) {
            return Err(format!(
                "the env file {}: line {} does not start with a variable name",
                path.display(),
                i + 1
            ));
        }
        let v = v.trim();
        let v = [('"', '"'), ('\'', '\'')]
            .iter()
            .find_map(|(a, b)| {
                (v.len() >= 2 && v.starts_with(*a) && v.ends_with(*b)).then(|| &v[1..v.len() - 1])
            })
            .unwrap_or(v);
        out.push((k.to_string(), v.to_string()));
    }
    Ok(out)
}

// ---- TIME ----------------------------------------------------------------------------

pub fn now_ms() -> u64 {
    system_time_to_ms(SystemTime::now())
}

/// RFC 3339 in UTC, to the millisecond.
/// Add `s` to a record's `saved_refs`, unless the same ref already names the same commit.
fn push_saved(v: &mut Vec<git::SavedRef>, s: &git::SavedRef) {
    if !v.iter().any(|x| x.name == s.name && x.sha == s.sha) {
        v.push(s.clone());
    }
}

/// Whether two paths name the same place (canonicalized when they exist).
fn same_path(a: &Path, b: &Path) -> bool {
    let c = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    c(a) == c(b)
}

pub fn rfc(ms: u64) -> String {
    use chrono::TimeZone;
    chrono::Utc
        .timestamp_millis_opt(ms as i64)
        .single()
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

pub fn ms_of(s: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.timestamp_millis().max(0) as u64)
}

fn ms_opt(s: &Option<String>) -> Option<u64> {
    s.as_deref().and_then(ms_of)
}

/// The `extra/` warning was recorded for this finish (a reply that finishes the run again
/// moves `finished_at` past an older warning, which then no longer counts).
fn extra_warned_since(rec: &RunRecord, fin: u64) -> bool {
    ms_opt(&rec.cleanup.extra_warned).is_some_and(|w| w >= fin)
}

fn dir_has_entries(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_some())
}

fn mark_artifacts_removed(dir: &Path, now: u64) {
    let at = rfc(now);
    let _ = update_run(dir, |r| {
        r.cleanup.artifacts_removed = Some(at.clone());
        r.cleanup.kept = false;
    });
}

// ---- THE RUN DIRECTORY ---------------------------------------------------------------

/// Read `run.json`.
pub fn read_run(dir: &Path) -> Result<RunRecord, String> {
    let text = std::fs::read_to_string(dir.join(RUN_JSON))
        .map_err(|e| format!("{}: {e}", dir.join(RUN_JSON).display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", dir.join(RUN_JSON).display()))
}

fn write_run(dir: &Path, rec: &RunRecord) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(rec).map_err(|e| e.to_string())?;
    write_atomic(&dir.join(RUN_JSON), &bytes)
        .map_err(|e| format!("could not write {}: {e}", dir.join(RUN_JSON).display()))
}

/// Whether `run.json` stores a merge decision ([`RunRecord::merges`]). A record from before
/// 0.244.0 has no `merges` key, which a plain read cannot tell from `false`.
fn stores_merges(dir: &Path) -> Result<bool, String> {
    #[derive(serde::Deserialize)]
    struct Stored {
        merges: Option<bool>,
    }
    let text = std::fs::read_to_string(dir.join(RUN_JSON))
        .map_err(|e| format!("{}: {e}", dir.join(RUN_JSON).display()))?;
    serde_json::from_str::<Stored>(&text)
        .map(|s| s.merges.is_some())
        .map_err(|e| format!("{}: {e}", dir.join(RUN_JSON).display()))
}

/// Store `merges` on a record that has no decision yet, under the run's `flock`. `Ok(false)`
/// when it already had one by the time the lock was held: that one stands.
fn store_merges_once(dir: &Path, merges: bool) -> Result<bool, String> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(RUN_LOCK))
        .map_err(|e| format!("could not open {}: {e}", dir.join(RUN_LOCK).display()))?;
    git::flock_exclusive(&lock).map_err(|e| format!("could not lock run.json: {e}"))?;
    if stores_merges(dir)? {
        return Ok(false);
    }
    let mut rec = read_run(dir)?;
    rec.merges = merges;
    write_run(dir, &rec)?;
    drop(lock);
    Ok(true)
}

/// Read, change and write `run.json` under the run's `flock`, which the runner takes too.
pub fn update_run(dir: &Path, f: impl FnOnce(&mut RunRecord)) -> Result<RunRecord, String> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(RUN_LOCK))
        .map_err(|e| format!("could not open {}: {e}", dir.join(RUN_LOCK).display()))?;
    git::flock_exclusive(&lock).map_err(|e| format!("could not lock run.json: {e}"))?;
    let mut rec = read_run(dir)?;
    f(&mut rec);
    write_run(dir, &rec)?;
    drop(lock);
    Ok(rec)
}

/// `exit.json`, if the runner wrote one.
pub fn read_exit(dir: &Path) -> Option<ExitInfo> {
    let text = std::fs::read_to_string(dir.join(EXIT_JSON)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write `exit.json`.
pub fn write_exit(dir: &Path, exit: &ExitInfo) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(exit).map_err(|e| e.to_string())?;
    write_atomic(&dir.join(EXIT_JSON), &bytes)
        .map_err(|e| format!("could not write exit.json: {e}"))
}

/// Every run directory with a readable `run.json`, and the names of those without one.
pub fn scan_runs(runs_dir: &Path) -> (Vec<(PathBuf, RunRecord)>, Vec<String>) {
    let mut runs = Vec::new();
    let mut orphans = Vec::new();
    let Ok(rd) = std::fs::read_dir(runs_dir) else {
        return (runs, orphans);
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        match read_run(&p) {
            Ok(r) => runs.push((p, r)),
            Err(_) if !p.join(RUN_JSON).exists() => {
                orphans.push(e.file_name().to_string_lossy().into_owned())
            }
            Err(e) => eprintln!("jesse-bridge: hostrun: {e}"),
        }
    }
    runs.sort_by(|a, b| {
        a.1.created_at
            .cmp(&b.1.created_at)
            .then(a.1.run_id.cmp(&b.1.run_id))
    });
    orphans.sort();
    (runs, orphans)
}

// ---- RUN IDS, BRANCHES AND THE PROMPT --------------------------------------------------

/// The `n`th name a base takes: the base itself, then `b` … `z`, then `-27`, `-28`, ….
pub fn nth_run_id(base: &str, n: usize) -> String {
    match n {
        0 => base.to_string(),
        1..=25 => format!("{base}{}", (b'a' + n as u8) as char),
        _ => format!("{base}-{}", n + 1),
    }
}

/// Reserve the next free run id for `base` by creating its directory, so two starts at once can
/// never take the same one. Every earlier directory counts, whatever its status, so an id (and the
/// branch, the Inbox file and the launchd label made from it) is never reused.
pub fn allocate_run_id(runs_dir: &Path, base: &str) -> Result<String, String> {
    allocate_run_id_except(runs_dir, base, |_| false)
}

/// [`allocate_run_id`], also passing over every id `taken` names: the run ids of cloud Jobs no
/// record owns (an earlier bridge's), so a new run never shares an id with one.
pub fn allocate_run_id_except(
    runs_dir: &Path,
    base: &str,
    taken: impl Fn(&str) -> bool,
) -> Result<String, String> {
    std::fs::create_dir_all(runs_dir)
        .map_err(|e| format!("could not create {}: {e}", runs_dir.display()))?;
    for n in 0..10_000 {
        let id = nth_run_id(base, n);
        if taken(&id) {
            continue;
        }
        match std::fs::create_dir(runs_dir.join(&id)) {
            Ok(()) => return Ok(id),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("could not create the run directory {id}: {e}")),
        }
    }
    Err(format!("no free run id for {base}"))
}

/// Lowercase letters, digits and single hyphens.
pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() {
            c
        } else {
            '-'
        };
        if c == '-' && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push(c);
        if out.chars().count() >= max {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

/// `<run_id lowercased>-<slug of the item text, at most 40>`, or the lowercased id alone.
pub fn branch_name(run_id: &str, text: Option<&str>) -> String {
    let id = run_id.to_lowercase();
    match text.map(|t| slugify(t, BRANCH_TEXT_CHARS)) {
        Some(s) if !s.is_empty() => format!("{id}-{s}"),
        _ => id,
    }
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3
        && (t.chars().all(|c| c == '-')
            || t.chars().all(|c| c == '*')
            || t.chars().all(|c| c == '_'))
}

fn is_checkbox(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("- [ ]") || t.starts_with("- [x]") || t.starts_with("- [X]")
}

/// The draft's `## PROMPT` section, byte for byte: everything after the heading line, up to the
/// horizontal rule that comes before its archive checkboxes (or the end of the file). `None`
/// when there is no such heading or the section is blank.
pub fn prompt_section(src: &str) -> Option<String> {
    let mut start = None;
    let mut offset = 0;
    for line in src.split_inclusive('\n') {
        offset += line.len();
        if line.trim_end() == "## PROMPT" {
            start = Some(offset);
            break;
        }
    }
    let body = &src[start?..];
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let footer = lines.iter().rposition(|l| is_rule(l)).filter(|&hr| {
        let after = &lines[hr + 1..];
        after.iter().any(|l| is_checkbox(l))
            && after.iter().all(|l| l.trim().is_empty() || is_checkbox(l))
    });
    let end: usize = match footer {
        Some(hr) => lines[..hr].iter().map(|l| l.len()).sum(),
        None => body.len(),
    };
    let section = &body[..end];
    (!section.trim().is_empty()).then(|| section.to_string())
}

/// Where the run is, for the generated section: the repository, its branch, the branch it was
/// cut from, and the run directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPlace<'a> {
    pub run_id: &'a str,
    pub repo: &'a str,
    pub branch: &'a str,
    pub default_branch: &'a str,
    pub run_dir: &'a Path,
    /// `keep_days`: how long after the run finishes its `extra/` is kept.
    pub keep_days: u64,
    /// Ask for `[<run_id>]` at the start of the pull request title.
    pub pr_title_tag: bool,
    /// A reviewed run: [`review::REVIEWED_RUN_SENTENCE`] (or its local form) follows the rules.
    pub reviewed: bool,
    /// A repository in `[devjob] workflow_repos`: [`review::WORKFLOW_PARAGRAPH`] and who merges
    /// come last.
    pub workflow: bool,
    /// The run merges its own pull request ([`RunRecord::merges`]): who merges is
    /// [`review::WHO_MERGES_STUDIO`], else [`review::WHO_MERGES_HUMAN`].
    pub merges: bool,
}

/// The generated section's first paragraph, exactly: where the run is, and that this replaces
/// whatever machine or directory the prompt names.
pub fn place_paragraph(p: &RunPlace) -> String {
    if is_local_repo(p.repo) {
        return format!(
            "You are running on the Mac Studio as a Studio run, in a fresh worktree of {} (Studio \
             only) on branch {}, cut from {}. Wherever the prompt above names another machine, \
             host, user or directory to work in, this worktree replaces it: do not change \
             machines, do not stop because the host differs, and do not work in any other \
             checkout of this repository. If the work needs another repository, clone it under \
             {}/{EXTRA_DIR}/ and work there. {}",
            p.repo,
            p.branch,
            p.default_branch,
            p.run_dir.display(),
            extra_sentence(p)
        );
    }
    format!(
        "You are running on the Mac Studio as a Studio run, in a fresh worktree of {} on branch \
         {}, cut from origin/{}. Wherever the prompt above names another machine, host, user or \
         directory to work in, this worktree replaces it: do not change machines, do not stop \
         because the host differs, and do not work in any other checkout of this repository. If \
         the work needs another repository, clone it under {}/{EXTRA_DIR}/ and work there. {}",
        p.repo,
        p.branch,
        p.default_branch,
        p.run_dir.display(),
        extra_sentence(p)
    )
}

/// The sentence after the `extra/` instruction: that folder is temporary.
fn extra_sentence(p: &RunPlace) -> String {
    let days = if p.keep_days == 1 {
        "1 day".to_string()
    } else {
        format!("{} days", p.keep_days)
    };
    format!(
        "Everything under {}/{EXTRA_DIR}/ is deleted {days} after the run finishes, so anything \
         a later run or a person needs must be pushed to its remote or written outside the run \
         directory before the run ends.",
        p.run_dir.display()
    )
}

/// The generated section's second paragraph, exactly. The pull request title sentence only
/// when `pr_title_tag`.
pub fn generated_paragraph(run_id: &str, pr_title_tag: bool) -> String {
    let lower = run_id.to_lowercase();
    let title = if pr_title_tag {
        format!(" and put [{run_id}] at the start of the pull request title")
    } else {
        String::new()
    };
    format!(
        "This run is {run_id}. Start every branch name with {lower}-{title}. Other runs and \
         people work on this repository at the \
         same time: before your final verification, and again right before any merge, fetch \
         the latest default branch, merge or rebase it into your branch, resolve any conflicts, \
         and re-run your checks. Keep everything you create inside your working directory or \
         the system temporary directory. When you finish, or stop early, write your complete \
         report back, the same text you would answer with, to the file named in the \
         environment variable JESSE_RUN_REPORT, then answer as usual. If you need a decision \
         from Jeremy to continue, stop, make the first line of that report NEEDS YOU: followed \
         by the one question, and end the run. {AWAITING_MERGE_SENTENCE}"
    )
}

/// What every Studio run is told after the `NEEDS YOU:` rule, exactly: how to wait for a merge it
/// may not make itself.
pub const AWAITING_MERGE_SENTENCE: &str = "If the only thing left before your next step is \
Jeremy merging a pull request you may not merge yourself, get CI green on that pull request's \
head, then end the turn with a first line of AWAITING MERGE: followed by the pull request's full \
https:// URL. Never poll for the merge yourself: the bridge watches it, and after the merge this \
session is resumed with the merge commit SHA.";

/// The line every Studio run is told about where it builds, exactly: the runner points
/// `CARGO_TARGET_DIR` and `TMPDIR` into the run directory ([`runner::build_dirs`]).
pub const BUILD_DIRS_SENTENCE: &str = "Build into $CARGO_TARGET_DIR and use $TMPDIR for scratch; \
do not create other target folders or write build output to /tmp.";

/// What a local repository's run is told in place of the push, pull request and fetch
/// sentences, exactly.
pub const LOCAL_REPO_SENTENCE: &str = "This repository exists only on the Mac Studio and has no \
remote: there is no push, no pull request and no CI. Wherever the prompt above asks for a branch \
push, a pull request, CI or a merge, do this instead: commit on your branch, and once your \
verification passes, merge your branch into main of this repository with a fast forward (rebase \
onto main first if it moved), then report the main commit.";

/// [`generated_paragraph`] for a local repository: the same rules, with [`LOCAL_REPO_SENTENCE`]
/// where the pull request title and the fetch before a merge were.
pub fn generated_paragraph_local(run_id: &str) -> String {
    let lower = run_id.to_lowercase();
    format!(
        "This run is {run_id}. Start every branch name with {lower}-. {LOCAL_REPO_SENTENCE} Keep \
         everything you create inside your working directory or the system temporary directory. \
         When you finish, or stop early, write your complete report back, the same text you \
         would answer with, to the file named in the environment variable JESSE_RUN_REPORT, \
         then answer as usual. If you need a decision from Jeremy to continue, stop, make the \
         first line of that report NEEDS YOU: followed by the one question, and end the run. \
         {AWAITING_MERGE_SENTENCE}"
    )
}

/// The heading the generated section of a served prompt opens with ([`served_prompt`]).
pub const GENERATED_HEADING: &str = "### Run ID and report";

/// The prompt a run is served: the section byte for byte, a blank line, then the generated
/// section (where the run is, then the run's rules, then [`BUILD_DIRS_SENTENCE`], then for a
/// reviewed run [`review::REVIEWED_RUN_SENTENCE`] or [`review::REVIEWED_RUN_SENTENCE_LOCAL`], then
/// for a repository in `[devjob] workflow_repos` [`review::WORKFLOW_PARAGRAPH`] and
/// [`review::WHO_MERGES_STUDIO`], or [`review::WHO_MERGES_HUMAN`] for a run that does not merge,
/// unless the section already carries the paragraph) and nothing
/// else. Every later round resumes this session, and a round that starts a fresh one is given
/// this prompt again ([`author::fresh_round_text`]), so each session sees the paragraph once.
pub fn served_prompt(section: &str, place: &RunPlace) -> String {
    let mut s = section.to_string();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    if !s.ends_with("\n\n") {
        s.push('\n');
    }
    s.push_str(GENERATED_HEADING);
    s.push_str("\n\n");
    s.push_str(&place_paragraph(place));
    s.push_str("\n\n");
    if is_local_repo(place.repo) {
        s.push_str(&generated_paragraph_local(place.run_id));
    } else {
        s.push_str(&generated_paragraph(place.run_id, place.pr_title_tag));
    }
    s.push_str("\n\n");
    s.push_str(BUILD_DIRS_SENTENCE);
    if place.reviewed {
        s.push_str("\n\n");
        s.push_str(if is_local_repo(place.repo) {
            review::REVIEWED_RUN_SENTENCE_LOCAL
        } else {
            review::REVIEWED_RUN_SENTENCE
        });
    }
    if place.workflow && !is_local_repo(place.repo) {
        let who = if place.merges {
            review::WHO_MERGES_STUDIO
        } else {
            review::WHO_MERGES_HUMAN
        };
        if let Some(w) = review::workflow_text(section, who) {
            s.push_str("\n\n");
            s.push_str(&w);
        }
    }
    s.push('\n');
    s
}

// ---- ELIGIBILITY -----------------------------------------------------------------------

/// A strand item that may run on the Studio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioItem {
    pub strand: String,
    pub item_id: String,
    pub item_text: String,
    pub prompt_path: String,
    pub repo: String,
    pub model: Option<String>,
    /// The draft's `devjob-reviewer:`, when it has one: an id, a list, or `none`.
    pub reviewer: Option<review::ReviewerArg>,
    /// The draft's `devjob-priority:`, when it has one.
    pub priority: Option<Priority>,
    /// The `## PROMPT` section, byte for byte.
    pub section: String,
}

/// The front matter key that makes a draft's run a reviewed one.
pub const REVIEWER_KEY: &str = "devjob-reviewer";

/// A draft's `devjob-reviewer:`: one id (`devjob-reviewer: codex-write`), a YAML list (flow,
/// `[codex-write, glm]`, or block, one `- id` per line under the key), or `none`. Checked for
/// shape ([`review::choose`]); whether the registry knows each id is asked when the run is
/// started.
pub fn draft_reviewer(path: &str, src: &str) -> Result<Option<review::ReviewerArg>, String> {
    let Some(arg) = front_matter_reviewer(src) else {
        return Ok(None);
    };
    match review::choose(Some(&arg)) {
        Ok(_) => Ok(Some(arg)),
        Err(e) => Err(format!(
            "{path}: {REVIEWER_KEY} {}",
            e.strip_prefix("reviewer ").unwrap_or(&e)
        )),
    }
}

/// A draft's `devjob-priority:` ([`PRIORITY_KEY`]): one of [`Priority::NAMES`]. `None` when the key
/// is absent or empty; an unknown value is refused, never read as `normal`.
pub fn draft_priority(path: &str, src: &str) -> Result<Option<Priority>, String> {
    match fm(src, PRIORITY_KEY) {
        None => Ok(None),
        // The comment comes off before the quotes: in `"high" # release` the comment hides the
        // closing quote from `fm`, which then hands the whole line back still quoted.
        Some(v) => match unquote(strip_comment(&v)).as_str() {
            "" => Ok(None),
            v => Priority::parse(v).map(Some).map_err(|e| {
                format!(
                    "{path}: {PRIORITY_KEY} {}",
                    e.trim_start_matches("priority ")
                )
            }),
        },
    }
}

/// One YAML scalar with one pair of surrounding quotes removed, trimmed.
fn unquote(v: &str) -> String {
    let v = v.trim();
    ['"', '\'']
        .iter()
        .find_map(|q| v.strip_prefix(*q).and_then(|r| r.strip_suffix(*q)))
        .unwrap_or(v)
        .trim()
        .to_string()
}

/// [`REVIEWER_KEY`] in a draft's front matter, as written: a scalar, a flow list or a block
/// list. `None` when the key is absent or empty.
fn front_matter_reviewer(src: &str) -> Option<review::ReviewerArg> {
    let lines: Vec<&str> = src.lines().collect();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return None;
    }
    let end = lines.iter().skip(1).position(|l| l.trim() == "---")? + 1;
    let body = &lines[1..end];
    let at = body.iter().position(|l| {
        l.split_once(':')
            .is_some_and(|(k, _)| k.trim() == REVIEWER_KEY && !l.starts_with([' ', '\t']))
    })?;
    let value = body[at]
        .split_once(':')
        .map(|(_, v)| strip_comment(v))
        .unwrap_or("");
    if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        let items: Vec<String> = inner
            .split(',')
            .map(unquote)
            .filter(|s| !s.is_empty())
            .collect();
        return Some(review::ReviewerArg::Many(items));
    }
    if !value.is_empty() {
        let v = unquote(value);
        return (!v.is_empty()).then_some(review::ReviewerArg::One(v));
    }
    // A block list: one `- id` a line, blank lines and comments between them skipped, ending at
    // the next key. A key with nothing under it is no setting at all.
    let mut items: Vec<String> = Vec::new();
    for l in &body[at + 1..] {
        let t = strip_comment(l);
        if t.is_empty() {
            continue;
        }
        match t.strip_prefix('-') {
            Some(item) if l.starts_with([' ', '\t', '-']) => {
                let v = unquote(item);
                if !v.is_empty() {
                    items.push(v);
                }
            }
            _ => break,
        }
    }
    (!items.is_empty()).then_some(review::ReviewerArg::Many(items))
}

/// A front matter value without its YAML comment (` # …`, or a line that is only one), trimmed.
fn strip_comment(v: &str) -> &str {
    let t = v.trim();
    if t.starts_with('#') {
        return "";
    }
    match t.find(" #").or_else(|| t.find("\t#")) {
        Some(i) => t[..i].trim(),
        None => t,
    }
}

/// Whether a draft's front matter sends it to the Studio.
pub fn draft_is_studio(src: &str) -> bool {
    fm(src, HOST_KEY).as_deref() == Some("studio")
}

/// How a strand item came to be started, which decides how its repository is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptIn<'a> {
    /// A `kind = "devjob"` strand schedule entry: the draft must say `devjob-repo` and
    /// `devjob-host: studio`, exactly as before.
    Schedule,
    /// A person asked (`POST /jesse/runs`, `devjob_start` with `host: "studio"`): asking is the
    /// opt in. The repository is the draft's `devjob-repo`, else `repo`, else the strand's one
    /// `repos:` entry.
    Request { repo: Option<&'a str> },
    /// [`OptIn::Request`], and where that names no repository because the strand lists none,
    /// the Studio only `local/<strand slug, lowercased>`. What a run started on the Studio uses.
    RequestOrLocal { repo: Option<&'a str> },
}

/// A model id a draft's `devjob-model` may name.
fn check_model(path: &str, model: &Option<String>) -> Result<(), String> {
    if let Some(m) = model {
        if m.is_empty()
            || m.len() > 200
            || !m.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/' | '@')
            })
        {
            return Err(format!("{path}: devjob-model {m:?} is not a model id"));
        }
    }
    Ok(())
}

/// The local repository a strand that lists no repos falls back to: `local/<slug, lowercased>`.
pub fn strand_local_repo(slug: &str) -> Result<String, String> {
    local_repo(&slug.to_lowercase()).ok_or_else(|| {
        format!(
            "strand {slug} lists no repos and its slug makes no local repository name: pass repo"
        )
    })
}

/// The repository a requested run of a draft goes to: the draft's `devjob-repo`, else the
/// caller's `repo`, else the strand's `repos:` when it lists exactly one. With `local`, a strand
/// that lists none gives [`strand_local_repo`] instead of an error.
fn request_repo(
    path: &str,
    src: &str,
    repo: Option<&str>,
    strand: Option<(&str, &[String])>,
    local: bool,
) -> Result<String, String> {
    if let Some(r) = fm(src, "devjob-repo") {
        if !valid_repo(&r) {
            return Err(format!("{path}: devjob-repo {r:?} is not owner/name"));
        }
        return Ok(r);
    }
    if let Some(r) = repo {
        if !valid_repo(r) {
            return Err(format!("repo {r:?} is not owner/name"));
        }
        return Ok(r.to_string());
    }
    let Some((slug, repos)) = strand else {
        return Err(format!("{path} has no devjob-repo: pass repo"));
    };
    match repos {
        [one] if valid_repo(one) => Ok(one.clone()),
        [one] => Err(format!(
            "{path} has no devjob-repo and strand {slug}'s repos entry {one:?} is not owner/name: pass repo"
        )),
        [] if local => strand_local_repo(slug),
        [] => Err(format!(
            "{path} has no devjob-repo and strand {slug} lists no repos: pass repo"
        )),
        many => Err(format!(
            "{path} has no devjob-repo and strand {slug} lists several repositories ({}): pass \
             repo with the one to use",
            many.join(", ")
        )),
    }
}

/// Step 8's checks for one item of a parsed note. `Err` is the reason it may not run.
/// `strand_repos` is the note's `repos:` front matter.
pub fn studio_item_of(
    notes_root: &Path,
    slug: &str,
    item: &crate::strands::StrandItem,
    strand_repos: &[String],
    opt_in: OptIn,
) -> Result<StudioItem, String> {
    if item.id.is_empty() {
        return Err("the line has no id".into());
    }
    if !devjob::valid_label_value(&item.id) {
        return Err(format!("the id {:?} cannot name a run", item.id));
    }
    if item.checked || item.section == StrandSection::Done {
        return Err(format!("{} is checked", item.id));
    }
    let Some(link) = item.link.as_deref() else {
        return Err(format!("{} links no draft", item.id));
    };
    let Some(path) = resolve_target(notes_root, link) else {
        return Err(format!("{}: the link [[{link}]] does not resolve", item.id));
    };
    if !path.starts_with(&format!("{DRAFTS_DIR}/")) {
        return Err(format!("{}: {path} is not under {DRAFTS_DIR}/", item.id));
    }
    if path.split('/').any(|seg| seg == ARCHIVE_SEGMENT) {
        return Err(format!("{}: {path} is archived", item.id));
    }
    let src = std::fs::read_to_string(notes_root.join(&path))
        .map_err(|e| format!("{}: {path} is unreadable: {e}", item.id))?;
    match fm(&src, "strand") {
        Some(s) if s == slug => {}
        Some(s) => return Err(format!("{path} belongs to strand {s}, not {slug}")),
        None => return Err(format!("{path} has no strand")),
    }
    match fm(&src, "strand-id") {
        Some(s) if s == item.id => {}
        Some(s) => return Err(format!("{path} is step {s}, not {}", item.id)),
        None => return Err(format!("{path} has no strand-id")),
    }
    let repo = match opt_in {
        OptIn::Schedule => {
            let Some(repo) = fm(&src, "devjob-repo") else {
                return Err(format!("{path} has no devjob-repo"));
            };
            if !valid_repo(&repo) {
                return Err(format!("{path}: devjob-repo {repo:?} is not owner/name"));
            }
            if !draft_is_studio(&src) {
                return Err(format!("{path} does not say {HOST_KEY}: studio"));
            }
            repo
        }
        OptIn::Request { repo } => {
            request_repo(&path, &src, repo, Some((slug, strand_repos)), false)?
        }
        OptIn::RequestOrLocal { repo } => {
            request_repo(&path, &src, repo, Some((slug, strand_repos)), true)?
        }
    };
    let model = fm(&src, "devjob-model");
    check_model(&path, &model)?;
    let reviewer = draft_reviewer(&path, &src)?;
    let priority = draft_priority(&path, &src)?;
    let Some(section) = prompt_section(&src) else {
        return Err(format!("{path} has no ## PROMPT section"));
    };
    Ok(StudioItem {
        strand: slug.to_string(),
        item_id: item.id.clone(),
        item_text: item.text.clone(),
        prompt_path: path,
        repo,
        model,
        reviewer,
        priority,
        section,
    })
}

/// Step 8's checks for the line `item_id` of `Strands/<slug>.md`.
pub fn studio_item(
    notes_root: &Path,
    slug: &str,
    item_id: &str,
    opt_in: OptIn,
) -> Result<StudioItem, String> {
    let (strand, item) = strand_line(notes_root, slug, item_id)?;
    studio_item_of(notes_root, slug, &item, &strand.repos, opt_in)
}

/// The strand note `Strands/<slug>.md` and its line `item_id`, with the checks every launch
/// that names a strand item makes: a safe slug, a note that exists, a strand not `done`, and
/// the line in it. Its draft is not consulted.
fn strand_line(
    notes_root: &Path,
    slug: &str,
    item_id: &str,
) -> Result<(crate::strands::Strand, crate::strands::StrandItem), String> {
    if !crate::strands::is_safe_slug(slug) {
        return Err(format!("no strand {slug:?}"));
    }
    let rel = format!("{STRANDS_DIR}/{slug}.md");
    let src = std::fs::read_to_string(notes_root.join(&rel))
        .map_err(|_| format!("no strand {slug:?}"))?;
    let strand = parse_strand(slug, &src);
    if strand.state.trim() == "done" {
        return Err(format!("strand {slug} is done"));
    }
    let Some(item) = strand.items.iter().find(|i| i.id == item_id).cloned() else {
        return Err(format!("{slug} has no line {item_id}"));
    };
    Ok((strand, item))
}

/// The strand item a free prompt or a draft names (`strand` and `item_id` beside `prompt` or
/// `draft`), checked as a strand line launch checks it ([`strand_line`], and a line that is
/// not ticked), trimmed. `None` when
/// it names none.
pub fn checked_strand_item(
    notes_root: &Path,
    item: Option<&(String, String)>,
) -> Result<Option<(String, String)>, String> {
    let Some((slug, id)) = item else {
        return Ok(None);
    };
    let (slug, id) = (slug.trim(), id.trim());
    let (strand, _) = strand_line(notes_root, slug, id)?;
    // A ticked line would close the run on the watcher's next pass, whatever it waits on.
    if strand
        .items
        .iter()
        .any(|i| i.id == id && (i.checked || i.section == StrandSection::Done))
    {
        return Err(format!("{id} is checked"));
    }
    Ok(Some((slug.to_string(), id.to_string())))
}

fn checked_step(
    notes_root: &Path,
    item: Option<&(String, String)>,
) -> Result<Option<(String, String)>, Refusal> {
    checked_strand_item(notes_root, item).map_err(Refusal::Invalid)
}

/// A draft started by its path, outside any strand line: a free run named after the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioDraft {
    pub prompt_path: String,
    pub repo: String,
    pub model: Option<String>,
    /// The draft's `devjob-reviewer:`, when it has one: an id, a list, or `none`.
    pub reviewer: Option<review::ReviewerArg>,
    /// The draft's `devjob-priority:`, when it has one.
    pub priority: Option<Priority>,
    pub section: String,
    /// The file's stem as a branch slug: the run is `s-<slug>`.
    pub slug: String,
}

/// The checks for a draft named by its path (`Projects/drafts/x.md`, or a wiki target that
/// resolves to one): under `Projects/drafts/` outside `archive`, with a `## PROMPT` section.
/// Its strand and strand id are not consulted.
pub fn studio_draft(
    notes_root: &Path,
    draft: &str,
    repo: Option<&str>,
) -> Result<StudioDraft, String> {
    studio_draft_with(notes_root, draft, repo, false)
}

/// [`studio_draft`], and where neither the draft nor `repo` names a repository, a local one: a
/// draft of a strand that lists no repos uses `local/<strand slug, lowercased>`, a loose draft
/// (no strand, or no such strand note) `local/scratch`. A draft of a strand that lists
/// repositories still needs `repo`. What a run started on the Studio uses.
pub fn studio_draft_or_local(
    notes_root: &Path,
    draft: &str,
    repo: Option<&str>,
) -> Result<StudioDraft, String> {
    studio_draft_with(notes_root, draft, repo, true)
}

/// The local repository a draft that names none falls back to, or `None` when its strand lists
/// repositories (so the caller must still pick one).
fn draft_local_repo(notes_root: &Path, src: &str) -> Result<Option<String>, String> {
    let Some(slug) = fm(src, "strand").filter(|s| crate::strands::is_safe_slug(s)) else {
        return Ok(local_repo(LOCAL_SCRATCH));
    };
    let Ok(note) = std::fs::read_to_string(notes_root.join(format!("{STRANDS_DIR}/{slug}.md")))
    else {
        return Ok(local_repo(LOCAL_SCRATCH));
    };
    if parse_strand(&slug, &note).repos.is_empty() {
        strand_local_repo(&slug).map(Some)
    } else {
        Ok(None)
    }
}

fn studio_draft_with(
    notes_root: &Path,
    draft: &str,
    repo: Option<&str>,
    local: bool,
) -> Result<StudioDraft, String> {
    let target = draft.trim();
    let Some(path) = resolve_target(notes_root, target) else {
        return Err(format!("the draft {target:?} does not resolve to a file"));
    };
    if path.split('/').any(|seg| seg == "..") {
        return Err(format!("the draft {target:?} does not resolve to a file"));
    }
    if !path.starts_with(&format!("{DRAFTS_DIR}/")) {
        return Err(format!("{path} is not under {DRAFTS_DIR}/"));
    }
    if path.split('/').any(|seg| seg == ARCHIVE_SEGMENT) {
        return Err(format!("{path} is archived"));
    }
    let src = std::fs::read_to_string(notes_root.join(&path))
        .map_err(|e| format!("{path} is unreadable: {e}"))?;
    let local_fallback = if local && repo.is_none() && fm(&src, "devjob-repo").is_none() {
        draft_local_repo(notes_root, &src)?
    } else {
        None
    };
    let repo = match local_fallback {
        Some(r) => r,
        None => request_repo(&path, &src, repo, None, false)?,
    };
    let model = fm(&src, "devjob-model");
    check_model(&path, &model)?;
    let reviewer = draft_reviewer(&path, &src)?;
    let priority = draft_priority(&path, &src)?;
    let Some(section) = prompt_section(&src) else {
        return Err(format!("{path} has no ## PROMPT section"));
    };
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(&path)
        .trim_end_matches(".md");
    let slug = slugify(stem, BRANCH_TEXT_CHARS);
    if !valid_slug(&slug) {
        return Err(format!("{path}: its name makes no branch slug"));
    }
    Ok(StudioDraft {
        prompt_path: path,
        repo,
        model,
        reviewer,
        priority,
        section,
        slug,
    })
}

// ---- WHERE REPORTS GO -----------------------------------------------------------------

/// Sends one agent turn. The bridge's own `start_turn`, or a test's recorder.
pub trait TurnSender: Send + Sync {
    fn send(&self, text: String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;
}

/// The turn a Studio run event submits: a `tell` of `text` ([`start_turn_text`] or
/// [`report_turn_text`]), folded away by the apps as a Studio run and marked with
/// [`STUDIO_RUN_ORIGIN`], which is what wraps it in [`crate::prompt::RUN_EVENT_PREAMBLE`].
pub fn run_turn_request(text: String) -> JesseRequest {
    let mut req = JesseRequest::scheduled("tell", text, None);
    req.set_sent_for("Studio run");
    req.set_origin(STUDIO_RUN_ORIGIN);
    req
}

/// The bridge's turn, as a [`TurnSender`]: a `tell`, marked as the bridge's own studio-run
/// sender.
pub struct AppTurns {
    pub st: AppState,
}

impl TurnSender for AppTurns {
    fn send(&self, text: String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> {
        let st = self.st.clone();
        Box::pin(async move {
            match start_turn(&st, run_turn_request(text.clone()), None).await {
                Ok(TurnStart::Accepted { job_id, .. }) => {
                    eprintln!("jesse-bridge: hostrun TURN {text:?} job={job_id}");
                    Ok(())
                }
                Ok(TurnStart::Invalid { status, message }) | Err((status, message)) => {
                    Err(format!("the turn was refused ({status}): {message}"))
                }
            }
        })
    }
}

/// A registry model, as a reviewer: what [`Reviewer::check`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerInfo {
    /// The registry id, canonical (an alias resolved).
    pub id: String,
    pub label: String,
    pub harness: String,
}

/// One reviewer answer to get: the model, the whole prompt, the reviewer's own worktree and the
/// longest it may take.
#[derive(Debug, Clone)]
pub struct ReviewCall {
    pub reviewer: String,
    pub prompt: String,
    pub cwd: PathBuf,
    pub timeout: Duration,
}

/// Runs a reviewer. The bridge's own ([`AppReviewer`]: the model registry, its health and its
/// harnesses), or a test's.
pub trait Reviewer: Send + Sync {
    /// Whether `id` may review now: known to the registry, configured, healthy, and on a harness
    /// with a read only posture its level allows ([`review::review_capability`]). `Err` says why
    /// not, by name.
    fn check(&self, id: &str) -> Result<ReviewerInfo, String>;
    /// One answer, through the reviewer's own harness at its read only posture.
    fn review(
        &self,
        call: ReviewCall,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;
}

/// The bridge's reviewer: any [`ModelRegistry`] entry, through whichever harness the entry names.
pub struct AppReviewer {
    pub st: AppState,
}

/// [`Reviewer::check`] against a config and a health store: the registry entry, its health, and
/// its harness's read only posture.
pub fn check_reviewer(
    cfg: &Config,
    health: &HealthStore,
    id: &str,
) -> Result<(ReviewerInfo, Capability), String> {
    let id = id.trim();
    let Some(m) = cfg.model_registry.get(id) else {
        return Err(format!("reviewer {id:?} is not a model this bridge knows"));
    };
    let h = model_health(m, health);
    if !h.configured {
        return Err(format!(
            "reviewer {:?} is not configured on this bridge",
            m.id
        ));
    }
    if !h.healthy {
        return Err(format!("reviewer {:?} is unhealthy right now", m.id));
    }
    let cap = review::review_capability(&m.harness)
        .map_err(|e| format!("reviewer {:?} cannot review: {e}", m.id))?;
    let Some(harness) = cfg.harnesses.get(&m.harness) else {
        return Err(format!(
            "reviewer {:?} names harness {:?}, which this bridge does not run",
            m.id, m.harness
        ));
    };
    if !harness.expresses(cap) {
        return Err(format!(
            "reviewer {:?} cannot review: harness {} has no {} posture",
            m.id,
            m.harness,
            capability_label(cap)
        ));
    }
    if m.level < cap {
        return Err(format!(
            "reviewer {:?} cannot review: its level is {} and a review on {} needs {}",
            m.id,
            capability_label(m.level),
            m.harness,
            capability_label(cap)
        ));
    }
    Ok((
        ReviewerInfo {
            id: m.id.clone(),
            label: m.label.clone(),
            harness: m.harness.clone(),
        },
        cap,
    ))
}

impl Reviewer for AppReviewer {
    fn check(&self, id: &str) -> Result<ReviewerInfo, String> {
        check_reviewer(&self.st.cfg, &self.st.health, id).map(|(info, _)| info)
    }

    fn review(
        &self,
        call: ReviewCall,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        let st = self.st.clone();
        Box::pin(async move {
            let (info, cap) = check_reviewer(&st.cfg, &st.health, &call.reviewer)?;
            let Some(m) = st.cfg.model_registry.get(&info.id) else {
                return Err(format!("reviewer {:?} left the registry", info.id));
            };
            eprintln!(
                "jesse-bridge: hostrun REVIEW → model '{}' (harness {}, {})",
                m.id,
                m.harness,
                capability_label(cap)
            );
            crate::claude::run_review_child(
                &st.cfg,
                m,
                cap,
                &call.prompt,
                &call.cwd,
                call.timeout.as_secs().max(1),
            )
            .await
            .map_err(|(status, message)| format!("the reviewer failed ({status}): {message}"))
        })
    }
}

/// Where the watcher writes and whom it tells.
#[derive(Clone)]
pub struct RunSink {
    pub broker: Arc<LockBroker>,
    pub notifier: Option<Arc<dyn Notifier>>,
    pub turns: Option<Arc<dyn TurnSender>>,
}

/// One push or turn the synchronous half of a pass decided on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Push {
        title: String,
        body: String,
        run_id: String,
    },
    /// A run's start turn ([`start_turn_text`]), claimed for `run_id` ([`claim_start_turn`]).
    StartTurn { run_id: String, text: String },
}

/// Whether the run's round left work to review: its worktree's head has commits beyond the merge
/// base with its default branch (or its base, [`review::review_range`]). Read from the worktree
/// as it stands, without a fetch; a run with no worktree left none. Only an answer of no commits
/// ([`review::NO_COMMITS`]) is no work: a read that fails counts as work, so the review starts
/// and, when it cannot read the range either, asks Jeremy instead of the run going on unreviewed.
pub(crate) fn left_work(dir: &Path, rec: &RunRecord) -> bool {
    let worktree = dir.join(WORKTREE_DIR);
    if !worktree.exists() {
        return false;
    }
    let main_ref = if is_local_repo(&rec.repo) {
        git::LOCAL_DEFAULT_BRANCH.to_string()
    } else {
        format!("origin/{}", rec.default_branch.as_deref().unwrap_or("main"))
    };
    match review::review_range(&worktree, &main_ref, rec.base_sha.as_deref()) {
        Ok(_) => true,
        Err(e) if e == review::NO_COMMITS => false,
        Err(e) => {
            eprintln!(
                "jesse-bridge: hostrun {}: its range could not be read ({e}); taken as work",
                rec.run_id
            );
            true
        }
    }
}

// ---- THE INBOX REPORT --------------------------------------------------------------------

/// `Inbox/<date>-run-<run_id>.md`, or `-r<n>` for round 2 and later.
pub fn report_rel_path(date: &str, run_id: &str, round: u32) -> String {
    let inbox = crate::vaultwrites::INBOX_DIR;
    if round <= 1 {
        format!("{inbox}/{date}-run-{run_id}.md")
    } else {
        format!("{inbox}/{date}-run-{run_id}-r{round}.md")
    }
}

/// The report already written for this run's round, if any.
pub fn find_existing_report(notes_root: &Path, run_id: &str, round: u32) -> Option<String> {
    let inbox = notes_root.join(crate::vaultwrites::INBOX_DIR);
    let suffix = if round <= 1 {
        format!("-run-{run_id}.md")
    } else {
        format!("-run-{run_id}-r{round}.md")
    };
    for e in std::fs::read_dir(&inbox).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(&suffix) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        if fm(&text, "devjob").as_deref() == Some(run_id)
            && fm(&text, "round").as_deref() == Some(&round.to_string())
        {
            return Some(format!("{}/{name}", crate::vaultwrites::INBOX_DIR));
        }
    }
    None
}

/// The first `https://github.com/<owner>/<name>/pull/<n>` the report names.
/// The number at the end of a pull request URL.
pub fn pull_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// `text`, then a link to each review note in `notes`, as an answering round's report ends.
pub fn with_note_links(mut text: String, notes: &[String]) -> String {
    if notes.is_empty() {
        return text;
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push('\n');
    for note in notes {
        text.push_str(&format!("{}\n", review::note_link(note)));
    }
    text
}

pub fn pull_request_url(report: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = report[from..].find("https://github.com/") {
        let at = from + i;
        let rest = &report[at..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '\'' | '`' | ',')
            })
            .unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches('.');
        let parts: Vec<&str> = url["https://github.com/".len()..].split('/').collect();
        if parts.len() >= 4
            && parts[2] == "pull"
            && !parts[3].is_empty()
            && parts[3].chars().all(|c| c.is_ascii_digit())
        {
            return Some(format!(
                "https://github.com/{}/{}/pull/{}",
                parts[0], parts[1], parts[3]
            ));
        }
        from = at + "https://github.com/".len();
    }
    None
}

/// The Inbox note for one finished round: the front matter, then the report verbatim, then the
/// pull request link when the report names one.
pub fn render_inbox(rec: &RunRecord, round: u32, status: RunStatus, report: &str) -> String {
    render_inbox_with(rec, round, status, report, None)
}

/// [`render_inbox`], and for a local repository, after the report: where the work is, since
/// there is no pull request to point at. `local_main` is its `main`'s commit now.
pub fn render_inbox_with(
    rec: &RunRecord,
    round: u32,
    status: RunStatus,
    report: &str,
    local_main: Option<&str>,
) -> String {
    let mut s = format!(
        "---\ndevjob: {}\nrepo: {}\noutcome: {}\n",
        rec.run_id,
        rec.repo,
        status.outcome()
    );
    if let (Some(note), Some(id)) = (&rec.strand, &rec.item_id) {
        s.push_str(&format!(
            "strand: {note}\nstrand-id: {id}\nprompt: {}\n",
            rec.prompt_path.as_deref().unwrap_or("")
        ));
    }
    s.push_str("host: studio\n");
    s.push_str(&author_front_matter(rec));
    s.push_str(&format!(
        "session: {}\nbranch: {}\nround: {round}\n---\n\n",
        rec.session_id.as_deref().unwrap_or(""),
        rec.branch
    ));
    s.push_str(report);
    if let Some(url) = pull_request_url(report) {
        if !report.ends_with('\n') {
            s.push('\n');
        }
        s.push_str(&format!("\nPull request: [{url}]({url})\n"));
    }
    if is_local_repo(&rec.repo) {
        if !s.ends_with('\n') {
            s.push('\n');
        }
        s.push_str(&local_footer(rec, local_main));
    }
    s
}

/// The report with the lines [`save_on_stop`] gave (`Its work is saved on <ref> at <sha>.`, or why
/// a save failed) at its end, beside its other metadata lines.
pub fn with_saved_lines(mut text: String, lines: &[String]) -> String {
    if lines.is_empty() {
        return text;
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push('\n');
    for l in lines {
        text.push_str(l);
        text.push('\n');
    }
    text
}

/// The lines a local repository's Inbox report ends with.
pub fn local_footer(rec: &RunRecord, local_main: Option<&str>) -> String {
    format!(
        "\nRepository: {} (Studio only)\nBranch: {}\nmain: {}\n",
        rec.repo,
        rec.branch,
        local_main.unwrap_or("unknown")
    )
}

/// The first line of a report, trimmed.
pub fn first_line(report: &str) -> String {
    report
        .trim_start_matches('\u{feff}')
        .trim_start()
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

/// A round's report: `report.md` when the agent wrote one, else the last `result` event of the
/// round, else the last 200 readable log lines under a line saying no report was written.
pub fn round_report(dir: &Path, round: &Round) -> String {
    if let Ok(text) = std::fs::read_to_string(dir.join(REPORT_MD)) {
        if !text.trim().is_empty() {
            return text;
        }
    }
    let stream = stream::read_stream_from(dir, round.stream_offset);
    if let Some(r) = stream::last_result(&stream) {
        return r;
    }
    let lines = stream::tail_readable(&stream, FALLBACK_LOG_LINES);
    let mut s = String::from("No report was written. The last lines of the run's log follow.\n\n");
    for l in &lines {
        s.push_str(l);
        s.push('\n');
    }
    s
}

/// What a finished round came to.
pub fn round_status(round: &Round, exit: &ExitInfo, report: &str) -> RunStatus {
    if round.cancel_requested_at.is_some() {
        RunStatus::Cancelled
    } else if first_line(report).starts_with(NEEDS_YOU_PREFIX) {
        RunStatus::NeedsYou
    } else if first_line(report).starts_with(AWAITING_MERGE_PREFIX) {
        // With no pull request URL to watch it is a question, never dropped.
        if awaiting_merge_pull(report).is_some() {
            RunStatus::AwaitingMerge
        } else {
            RunStatus::NeedsYou
        }
    } else if exit.code == Some(0) {
        RunStatus::Reported
    } else {
        RunStatus::Failed
    }
}

/// The turn a start sends, exactly.
pub fn start_turn_text(run_id: &str, item_id: &str, note: &str) -> String {
    format!("Run {run_id} started for {item_id} in Strands/{note}.")
}

/// Settle the start turn of a record written before 0.245.0, which has none: called just before
/// a queue records a round's start, so `started_at` still says whether the run ever started. A
/// strand item's run that never started, in its first round, is due (the queue sends its turn
/// when it starts); any other is taken as sent, so a restart never repeats one.
fn settle_start_turn(x: &mut RunRecord) {
    if x.start_turn.is_some() || x.step().is_none() {
        return;
    }
    let never_started = x.started_at.is_none()
        && x.rounds.len() <= 1
        && x.round()
            .is_none_or(|r| r.started_at.is_none() && r.outcome.is_none())
        && x.cloud
            .as_ref()
            .is_none_or(|c| c.jobs.is_empty() && c.limit_refused.is_empty());
    x.start_turn = Some(if never_started {
        StartTurn::Due
    } else {
        StartTurn::Sent
    });
}

/// The run in `dir` has started its round: when its start turn is due, mark it sent and answer
/// its text, once. Nothing when the record cannot be written, so a turn is never sent unrecorded.
/// Marked before it is sent, so a bridge that stops between the two loses that one turn rather
/// than ever sending it twice; a send that fails puts it back ([`HostRuns::send_start_turn`]).
fn claim_start_turn(dir: &Path) -> Option<String> {
    let mut text = None;
    update_run(dir, |x| {
        if x.start_turn != Some(StartTurn::Due) {
            return;
        }
        if let Some((strand, item)) = x.step() {
            text = Some(start_turn_text(&x.run_id, item, strand));
        }
        x.start_turn = Some(StartTurn::Sent);
    })
    .ok()?;
    text
}

/// The turn a report sends, exactly.
pub fn report_turn_text(run_id: &str, note: &str, inbox_rel: &str) -> String {
    let target = inbox_rel.strip_suffix(".md").unwrap_or(inbox_rel);
    format!("Run report for {run_id} in Strands/{note}: [[{target}]]")
}

/// Write `text` at `rel` under the write lock. `rel` names one run's round, so it is free unless
/// that round was already written, which [`find_existing_report`] answered before this.
async fn write_report(
    notes_root: &Path,
    broker: &LockBroker,
    run_id: &str,
    rel: &str,
    text: &str,
) -> Result<(), String> {
    let abs = notes_root.join(rel);
    let turn = format!("hostrun:{run_id}");
    let key = LockKey::Path(resolve_lock_path(&abs, "/"));
    if !broker.acquire_direct(&key, &turn, "report").await {
        return Err(format!("the write lock on {rel} was not free"));
    }
    let written = write_atomic(&abs, text.as_bytes());
    broker.release_call_direct(&turn, "report");
    written.map_err(|e| format!("could not write {rel}: {e}"))
}

/// Every git worktree of the run's repository inside its directory, the bridge's own
/// `worktree/` first, then any an agent made beside it (`runs/<ID>/wt4`).
fn run_worktrees_of(root: &Path, dir: &Path, rec: &RunRecord) -> Vec<git::RunWorktree> {
    let bare = git::bare_path(root, &rec.repo);
    let own = dir.join(WORKTREE_DIR);
    let mut v = if bare.join("HEAD").is_file() {
        git::run_worktrees(&bare, dir)
    } else {
        Vec::new()
    };
    if own.exists() && !v.iter().any(|w| same_path(&w.path, &own)) {
        v.push(git::RunWorktree {
            path: own.clone(),
            branch: Some(rec.branch.clone()),
        });
    }
    v.sort_by_key(|w| !same_path(&w.path, &own));
    v
}

/// When a Studio run stops: every worktree in its directory that holds work found nowhere
/// else is saved ([`git::save_if_unsaved`]), and each save is added to `saved_refs`. The
/// lines for its report: `Its work is saved on <ref> at <sha>.` for each save, and one per
/// save that failed. Never blocks the status change: a failure is only reported.
fn save_on_stop(root: &Path, dir: &Path, rec: &RunRecord) -> Vec<String> {
    if rec.on_cloud() {
        return Vec::new();
    }
    let own = dir.join(WORKTREE_DIR);
    let mut lines = Vec::new();
    let mut saved: Vec<git::SavedRef> = Vec::new();
    for w in run_worktrees_of(root, dir, rec) {
        let is_own = same_path(&w.path, &own);
        let name = w
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let branch = if is_own {
            rec.branch.clone()
        } else {
            w.branch
                .clone()
                .unwrap_or_else(|| format!("{}-{name}", rec.branch))
        };
        match git::save_if_unsaved(root, &rec.repo, &w.path, &branch, &rec.run_id) {
            Ok(None) => {}
            Ok(Some(s)) => {
                eprintln!(
                    "jesse-bridge: hostrun {}: {name}: {}",
                    rec.run_id,
                    s.report_line()
                );
                lines.push(s.report_line());
                saved.push(s);
            }
            Err(e) => {
                eprintln!(
                    "jesse-bridge: WARNING: hostrun {}: {name}: work not saved: {e}",
                    rec.run_id
                );
                lines.push(format!(
                    "The work in {name} could not be saved off this machine: {e}."
                ));
            }
        }
    }
    if !saved.is_empty() {
        let _ = update_run(dir, |r| {
            for s in &saved {
                push_saved(&mut r.saved_refs, s);
            }
        });
    }
    lines
}

/// The statuses whose build output goes as the run stops ([`remove_stop_build_output`]).
/// `paused` is not one: its next round reuses the build.
pub fn drops_build_output(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Reported | RunStatus::Failed | RunStatus::Interrupted | RunStatus::NeedsYou
    )
}

/// When a Studio run stops, after [`save_on_stop`]: its build output goes
/// ([`disk::stop_build_output`]: `target*` and `tmp/` in the run directory and every cargo build
/// folder under it, never a git checkout nor anything in one but its ignored `target*`), and the
/// bytes are added to `cleanup.build_freed_bytes`. The report line, `Build output removed:
/// <size>.`, when anything went.
pub fn remove_stop_build_output(dir: &Path, rec: &RunRecord, now: u64) -> Option<String> {
    if rec.on_cloud() {
        return None;
    }
    let paths = disk::stop_build_output(dir);
    if paths.is_empty() {
        return None;
    }
    let freed = disk::remove_all(&paths);
    let names: Vec<String> = paths
        .iter()
        .map(|p| {
            p.strip_prefix(dir)
                .unwrap_or(p)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    eprintln!(
        "jesse-bridge: hostrun {}: build output removed as the run stopped: {} ({})",
        rec.run_id,
        names.join(", "),
        disk::size(freed)
    );
    if freed == 0 {
        return None;
    }
    let at = rfc(now);
    let _ = update_run(dir, |r| {
        r.cleanup.build_freed_bytes = Some(r.cleanup.build_freed_bytes.unwrap_or(0) + freed);
        r.cleanup.artifacts_removed = Some(at.clone());
        r.cleanup.kept = false;
    });
    Some(format!("Build output removed: {}.", disk::size(freed)))
}

// ---- CLOSING A SETTLED RUN ----------------------------------------------------------------

/// `superseded by <run_id>`.
pub fn superseded_reason(run_id: &str) -> String {
    format!("superseded by {run_id}")
}

/// Close the run in `dir` with `reason` if, read again under its lock, its status is one `may`
/// accepts. Silent: one log line, no push and no turn. `Ok(None)` when its status had moved on.
fn close_run(
    dir: &Path,
    reason: &str,
    may: impl Fn(RunStatus) -> bool,
    now: u64,
) -> Result<Option<RunRecord>, String> {
    let mut closed = false;
    let rec = update_run(dir, |r| {
        if !may(r.status) {
            return;
        }
        if r.status == RunStatus::AwaitingMerge {
            if let Some(w) = r.merge_wait.as_mut() {
                w.end(&format!("closed ({reason})"), &rfc(now));
            }
        }
        r.attention = None;
        r.status = RunStatus::Closed;
        r.closed_reason = Some(reason.to_string());
        r.closed_at = Some(rfc(now));
        r.waiting_for = None;
        r.stalled_since = None;
        r.resume_at = None;
        if r.finished_at.is_none() {
            r.finished_at = Some(rfc(now));
        }
        closed = true;
    })?;
    if !closed {
        return Ok(None);
    }
    eprintln!("jesse-bridge: hostrun {}: closed ({reason})", rec.run_id);
    Ok(Some(rec))
}

/// A round's author to record before it starts ([`round_change`]).
#[derive(Debug, Clone)]
struct RoundChange {
    author: author::Author,
    /// What held Claude, when the author is an overflow agent of an `any` run.
    why: Option<String>,
    /// Why the round's author is not the previous round's ([`author::switch_reason`]).
    reason: Option<String>,
    /// The run's first start: the "Run started on" push.
    first: bool,
}

/// What a queue records before round `r.round()` starts. A run asked for Codex or Kimi by name
/// (`pinned`) has its author fixed once, at its first start, as before DJ57. An `any` run's
/// author for this round is `round_as` (Claude, or the overflow agent picked while Claude is
/// held, `held` saying why): recorded when it is not the run's current author, or is one with
/// no launch material yet. `None` when nothing changes: the round runs on the run's author.
fn round_change(
    r: &RunRecord,
    pinned: Option<author::Author>,
    round_as: Option<author::Author>,
    held: Option<&str>,
) -> Option<RoundChange> {
    let started = r.started_at.is_some()
        || r.cloud
            .as_ref()
            .is_some_and(|c| !c.jobs.is_empty() || !c.limit_refused.is_empty());
    if let Some(a) = pinned {
        return (a != author::Author::Claude && r.author_launch.is_none()).then_some(RoundChange {
            author: a,
            why: None,
            reason: None,
            first: true,
        });
    }
    let a = round_as?;
    let current = r.author();
    if a == current && (a == author::Author::Claude || r.author_launch.is_some()) {
        return None;
    }
    let why = (a != author::Author::Claude).then(|| held.unwrap_or_default().to_string());
    let reason = if started {
        author::switch_reason(current, a, held.unwrap_or_default())
    } else {
        why.clone()
    };
    Some(RoundChange {
        author: a,
        why,
        reason,
        first: !started,
    })
}

/// Whether a Studio run is paused for the usage limit among `runs`.
fn studio_paused_in(runs: &[(PathBuf, RunRecord)]) -> bool {
    runs.iter().any(|(_, r)| r.status == RunStatus::Paused)
}

/// The reviewer the run asked for that `id` stands for: back through each substitution that
/// stood a reviewer down for being the run's author ([`review::AUTHOR_STAND_DOWN`]), to the
/// first that was not. `id` itself when no author stood it in.
fn asked_reviewer(r: &RunRecord, id: &str) -> String {
    let mut id = id.to_string();
    for _ in 0..r.substituted.len() {
        match r.substituted.iter().rfind(|s| s.to == id) {
            Some(s) if s.reason.ends_with(review::AUTHOR_STAND_DOWN) => id = s.from.clone(),
            _ => break,
        }
    }
    id
}

/// Each stood down reviewer of `subs` ([`HostRuns::stand_down_author`]) replaced on `r`, or
/// taken off it.
fn apply_stand_down(
    r: &mut RunRecord,
    subs: &[(Result<review::Substitution, review::Skipped>, String)],
) {
    for (sub, label) in subs {
        match sub {
            Ok(s) => r.substitute_reviewer(s, label),
            // EVERY CHANGE IS REVIEWED: the last reviewer of a run on a repository with pull
            // requests stays on it. Its review then fails for being the author's own
            // ([`HostRuns::author_conflict`]), is retried by a fallback, and asks Jeremy if none
            // can stand in: the run never goes on unreviewed.
            Err(_) if r.reviewer_ids().len() == 1 && !is_local_repo(&r.repo) => {}
            Err(sk) => r.drop_reviewer(sk.clone()),
        }
    }
}

/// A run a cloud slot fixed an author for, given back before any Job of it ran (DJ45): the
/// cloud's launch material goes, and an overflow's author with it, so whichever host takes it
/// next decides again. A Codex or Kimi run asked for by name stays that agent's.
fn forget_cloud_author(x: &mut RunRecord) {
    if x.cloud.as_ref().is_some_and(|c| !c.jobs.is_empty()) {
        return;
    }
    x.author_launch = None;
    if x.overflow.take().is_some() {
        x.author = None;
        if let Some(cur) = x.round_mut() {
            cur.author = None;
            cur.author_reason = None;
        }
    }
}

/// Why Claude held a cloud run that overflowed (DJ45), for its record and its push: the cloud's
/// usage limit hold (`holding`), else pacing on the cloud's account.
fn cloud_claude_held_text(holding: bool, paced: Option<&PaceHold>, now: u64) -> String {
    match (holding, paced) {
        (false, Some(h)) => format!(
            "Claude is paced in the cloud ({} at {:.0}%) until {}",
            h.window,
            h.used_percent,
            local_clock(h.until_ms, now)
        ),
        _ => "Claude is held in the cloud for the usage limit".to_string(),
    }
}

/// Say why each queued run only the cloud may start waits: [`WAITING_CLOUD_LIMIT`] while the
/// cloud's usage limit hold is on (`holding`), [`WAITING_CLOUD`] again once it is not. A run
/// the Studio may start is left to the Studio's queue pass.
/// The Jobs a usage limit hold lets run: its probes and the runs no Claude account serves.
fn probes_in(runs: &[(PathBuf, RunRecord)]) -> HashSet<String> {
    runs.iter()
        .filter(|(_, r)| {
            r.status == RunStatus::Running
                && (r.cloud_limit().is_some_and(|l| l.probe) || r.claude_free())
        })
        .filter_map(|(_, r)| r.cloud.as_ref().and_then(|c| c.job_name.clone()))
        .collect()
}

/// When pool `pool`'s hold that `r` carried away from it ends ([`CloudPart::left_holds`]).
fn left_hold_until(r: &RunRecord, pool: &str) -> Option<u64> {
    r.cloud
        .as_ref()?
        .left_holds
        .iter()
        .filter(|h| h.pool == pool)
        .find_map(|h| ms_of(&h.until))
}

fn mark_cloud_waits(runs: &[(PathBuf, RunRecord)], held: impl Fn(&RunRecord) -> bool) {
    for (dir, r) in runs
        .iter()
        .filter(|(_, r)| r.status == RunStatus::Queued && r.main_red.is_none())
    {
        let want = if r.is_cloud() && !r.claude_free() && held(r) {
            WAITING_CLOUD_LIMIT
        } else if r.waiting_for.as_deref() == Some(WAITING_CLOUD_LIMIT) {
            WAITING_CLOUD
        } else {
            continue;
        };
        if r.waiting_for.as_deref() != Some(want) {
            let _ = update_run(dir, |x| {
                if x.status == RunStatus::Queued {
                    x.waiting_for = Some(want.to_string());
                }
            });
        }
    }
}

/// Whether a free cloud slot may take this run ([`HostRuns::take_for_cloud`]), its draft aside:
/// queued and waiting, never started, one round, a draft, a GitHub repository.
pub fn drainable(r: &RunRecord) -> bool {
    r.status == RunStatus::Queued
        && r.waiting_for.is_some()
        && r.started_at.is_none()
        && r.rounds.len() <= 1
        && r.round()
            .is_none_or(|x| x.started_at.is_none() && x.auto.is_none())
        && r.prompt_path.is_some()
        && !is_local_repo(&r.repo)
}

/// The cloud's own opt in for a start: a draft must say `devjob-host: cloud` or `any`. A draft
/// that cannot be read again (`src` `None`) is refused, never taken as opted in.
pub fn cloud_opt_in(path: Option<&str>, src: Option<&str>) -> Result<(), String> {
    match (path, src) {
        (None, _) => Ok(()),
        (Some(path), Some(src)) => crate::devjob::cloud::check_cloud_capable(path, src),
        (Some(path), None) => Err(format!(
            "{path} could not be read again to check its {HOST_KEY}"
        )),
    }
}

/// Whether a free cloud slot may take this queued run ([`HostRuns::take_for_cloud`]): one asked
/// for the cloud, or a [`drainable`] one that may run on either host. A record from before
/// 0.226.0 has no `host`, so its draft's `devjob-host: any` is read instead.
fn cloud_may_take(r: &RunRecord, notes_root: &Path) -> bool {
    if r.status != RunStatus::Queued {
        return false;
    }
    // A further round of a run on the cloud (a review's hand off, a reply): its Job comes next.
    if r.on_cloud() {
        return true;
    }
    match r.host {
        RunHost::Cloud => true,
        RunHost::Any => drainable(r),
        RunHost::Studio => {
            drainable(r)
                && r.prompt_path.as_deref().is_some_and(|p| {
                    std::fs::read_to_string(notes_root.join(p)).is_ok_and(|src| {
                        crate::devjob::cloud::DraftHost::of(&src).drains_to_cloud()
                    })
                })
        }
    }
}

/// Archive the run in `dir` with `reason` if, read again under its lock, its status is one
/// `may` accepts. An archived run keeps its first `archived_at` and reason. `Ok(Err(status))`
/// when its status had moved to one `may` refuses.
fn archive_run(
    dir: &Path,
    reason: &str,
    may: impl Fn(RunStatus) -> bool,
    now: u64,
) -> Result<Result<RunRecord, RunStatus>, String> {
    let mut refused = None;
    let rec = update_run(dir, |r| {
        if !may(r.status) {
            refused = Some(r.status);
            return;
        }
        if r.archived_at.is_none() {
            r.attention = None;
            r.archived_at = Some(rfc(now));
            r.archived_reason = Some(reason.to_string());
        }
    })?;
    Ok(match refused {
        Some(s) => Err(s),
        None => Ok(rec),
    })
}

/// Whether the strand item's Drafts line is checked or under `### Done`. `None` when the note or
/// the line can no longer be found, which settles nothing.
pub fn item_ticked(notes_root: &Path, slug: &str, item_id: &str) -> Option<bool> {
    if !crate::strands::is_safe_slug(slug) {
        return None;
    }
    let src = std::fs::read_to_string(notes_root.join(format!("{STRANDS_DIR}/{slug}.md"))).ok()?;
    let strand = parse_strand(slug, &src);
    let lines: Vec<_> = strand.items.iter().filter(|i| i.id == item_id).collect();
    if lines.is_empty() {
        return None;
    }
    Some(
        lines
            .iter()
            .any(|i| i.checked || i.section == StrandSection::Done),
    )
}

/// The statuses the watcher's automatic closes settle ([`HostRuns::close_settled`]: a ticked
/// line, a later run of the item, archived reports) and a start with `again` closes: waiting
/// on Jeremy, cut off or failed. Never `awaiting_merge`: none of those merges the pull request,
/// so only its merge watch or Jeremy settles that run.
pub fn settles_without_merge_wait(s: RunStatus) -> bool {
    matches!(
        s,
        RunStatus::NeedsYou | RunStatus::Interrupted | RunStatus::Failed
    )
}

/// Whether every report of the run is gone from where it was written and at least one of them
/// is in `Inbox/archive/` under the same name. A run with no report, or a report that is simply
/// missing, is not archived.
pub fn reports_archived(notes_root: &Path, rec: &RunRecord) -> bool {
    let paths: Vec<&str> = rec
        .rounds
        .iter()
        .filter_map(|x| x.report_path.as_deref())
        .collect();
    if paths.is_empty() || paths.iter().any(|p| notes_root.join(p).exists()) {
        return false;
    }
    paths.iter().any(|p| {
        p.rsplit('/')
            .next()
            .filter(|name| !name.is_empty() && *name != ".." && *name != ".")
            .is_some_and(|name| notes_root.join(INBOX_ARCHIVE_DIR).join(name).is_file())
    })
}

/// Move a note the bridge wrote under `Inbox/` into `Inbox/archive/` under the same name.
/// Returns where it is now; `None` when it is in neither place.
pub fn archive_note(notes_root: &Path, rel: &str) -> Option<String> {
    let name = Path::new(rel).file_name()?.to_str()?;
    if name.is_empty() || name == ".." || name == "." {
        return None;
    }
    let to_rel = format!("{INBOX_ARCHIVE_DIR}/{name}");
    let (from, to) = (notes_root.join(rel), notes_root.join(&to_rel));
    if !from.is_file() {
        return to.is_file().then_some(to_rel);
    }
    if from == to {
        return Some(to_rel);
    }
    std::fs::create_dir_all(to.parent()?).ok()?;
    match std::fs::rename(&from, &to) {
        Ok(()) => {
            eprintln!("jesse-bridge: hostrun: archived {rel} to {to_rel}");
            Some(to_rel)
        }
        Err(e) => {
            eprintln!("jesse-bridge: hostrun: could not archive {rel}: {e}");
            None
        }
    }
}

/// Who reviews a new run ([`HostRuns::resolve_reviewers`]).
struct Picked {
    infos: Vec<ReviewerInfo>,
    /// Default reviewers that cannot review now.
    skipped: Vec<review::Skipped>,
    /// Down defaults and the fallback that took each one's place.
    substituted: Vec<review::Substitution>,
    source: &'static str,
}

/// What review-time substitution decided for one review ([`HostRuns::substitute_down_defaults`]):
/// the fallback and its label, or why none could stand in.
type SubstituteOutcome = Result<(review::Substitution, String), String>;

/// The base, head and diff one review cycle reads ([`HostRuns::cycle_range`]).
#[derive(Debug, Clone)]
struct ReviewRange {
    base: String,
    head: String,
    diff: String,
}

/// What a finished reviewer gave: the range it read, its findings and the note.
#[derive(Debug, Clone)]
struct ReviewDone {
    head: String,
    base: String,
    findings: Vec<Finding>,
    angles: review::Angles,
    summary: String,
    path: String,
}

// ---- THE SERVICE -------------------------------------------------------------------------

/// How a run is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartKind {
    /// A strand's Drafts item. `scheduled` is a strand schedule entry, whose draft must opt in
    /// with `devjob-repo` and `devjob-host: studio`; otherwise a person asked, and `repo` is the
    /// repository they named, used when the draft names none ([`OptIn::Request`]).
    Item {
        strand: String,
        item_id: String,
        repo: Option<String>,
        scheduled: bool,
    },
    /// A draft by its path, with no strand line: a free run `s-<file stem>`. `item` names the
    /// strand item it continues ([`checked_strand_item`]): the draft still runs, not the line's.
    Draft {
        draft: String,
        repo: Option<String>,
        item: Option<(String, String)>,
    },
    /// A free prompt from a chat turn: `s-<slug>`. `item` (strand slug, item id) names the
    /// strand item it continues, recorded on the run so it supersedes the item's earlier runs
    /// and a later run of the item supersedes it ([`RunRecord::step`]); the prompt still runs,
    /// not the line's draft.
    Free {
        repo: String,
        prompt: String,
        slug: String,
        model: Option<String>,
        item: Option<(String, String)>,
    },
}

/// One start: what, who asked, and whether a second live run of the item is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRequest {
    pub kind: StartKind,
    pub origin: String,
    pub again: bool,
    /// Who reviews the run ([`review`]): a registry id, a list of them, or `none`. Wins over
    /// the draft's `devjob-reviewer:`; with neither, `[hostrun] default_reviewers` applies.
    pub reviewer: Option<review::ReviewerArg>,
    /// What the reviewer should look at most closely; needs a reviewer.
    pub review_focus: Option<String>,
    /// How soon the run wants a slot. Wins over the draft's `devjob-priority:`; with neither,
    /// `normal`.
    pub priority: Option<Priority>,
    /// Whether the run merges its own pull request: wins over the draft's `devjob-merge` and
    /// `workflow_repos` ([`review::decide_merges`]). A cloud start's is on its [`CloudPart`].
    pub merge: Option<bool>,
}

/// What a start answers.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StartedRun {
    pub run_id: String,
    pub status: RunStatus,
    pub waiting_for: Option<String>,
}

/// Why a start, reply or cancel was refused, and how a route should answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The item is not runnable, or the arguments are wrong: 400.
    Invalid(String),
    /// The item already has a live run: 409.
    Live(String),
    /// No such run: 404.
    NotFound(String),
    /// The run is in a state the action does not apply to: 409.
    State(String),
    /// Something on the machine failed: 500.
    Internal(String),
}

impl Refusal {
    pub fn message(&self) -> &str {
        match self {
            Refusal::Invalid(m)
            | Refusal::Live(m)
            | Refusal::NotFound(m)
            | Refusal::State(m)
            | Refusal::Internal(m) => m,
        }
    }

    pub fn status(&self) -> StatusCode {
        match self {
            Refusal::Invalid(_) => StatusCode::BAD_REQUEST,
            Refusal::Live(_) | Refusal::State(_) => StatusCode::CONFLICT,
            Refusal::NotFound(_) => StatusCode::NOT_FOUND,
            Refusal::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

/// The last space pass, for `GET /jesse/runs`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SpacePass {
    pub at: String,
    pub freed_bytes: u64,
    pub total_bytes: u64,
    pub free_bytes: Option<u64>,
    /// What each step freed, in the order they ran ([`FreedBy`]). Left out when the pass freed
    /// nothing outside the runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub freed_by: Vec<(String, u64)>,
}

/// The steps of a space pass, by name, and what each freed.
pub type FreedBy = Vec<(String, u64)>;

/// `orphan sweep 1.2 GB, Docker 3.0 GB, build output 0 B, ...`.
pub fn freed_by_text(f: &[(String, u64)]) -> String {
    f.iter()
        .map(|(k, b)| format!("{k} {}", disk::size(*b)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Timings of the housekeeping passes and what they last measured. Not run state: a restart
/// simply runs each pass again.
#[derive(Debug, Default)]
struct Housekeeping {
    last_cleanup_ms: Option<u64>,
    last_reconcile_ms: Option<u64>,
    last_space_pass: Option<SpacePass>,
    last_total_bytes: Option<u64>,
    orphans: Vec<String>,
    /// When the space pass last ran the orphan sweep, so a pump under pressure does not walk the
    /// temp folders every few seconds.
    last_sweep_ms: Option<u64>,
}

/// The `hostrun` service: the queue, the launcher and the watcher. One per process.
pub struct HostRuns {
    pub settings: HostRunSettings,
    notes_root: PathBuf,
    launcher: Arc<dyn Launcher>,
    forge: Arc<dyn Forge>,
    sink: OnceLock<RunSink>,
    /// Serialises every queue decision (a create, a start) against every other.
    gate: Mutex<()>,
    wake: tokio::sync::Notify,
    house: Mutex<Housekeeping>,
    /// Each run's `last_line`, kept while its stream is unchanged.
    last_lines: work::LastLines,
    /// Runs Jeremy unarchived since this bridge started: the automatic archive leaves them
    /// alone, so an Undo is not taken back by the next watcher pass. Not run state; a restart
    /// forgets it, and the rules apply again.
    unarchived: Mutex<HashSet<String>>,
    /// Who reviews ([`HostRuns::attach_reviewer`]). Until it is attached a reviewer is refused.
    reviewer: OnceLock<Arc<dyn Reviewer>>,
    /// The runs whose review task is running in this process. Not run state: a `reviewing` run
    /// with no task here (a restart) gets one at the next pass.
    reviewing: Mutex<HashSet<String>>,
    /// Each `awaiting_merge` run's check in flight ([`HostRuns::start_merge_checks`]). Not run
    /// state: a restart simply checks again.
    merge_checks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// At most one batch of attention reads can be in flight.
    attention_check: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Each land check in flight ([`HostRuns::start_land_checks`]), with its repository. Not run
    /// state: a restart simply checks again.
    land_checks: Mutex<HashMap<String, (String, tokio::task::JoinHandle<()>)>>,
    /// The runs the land sweep already looked for a pull request in their reports, in this
    /// process ([`HostRuns::backfill_landings`]). Not run state.
    land_seen: Mutex<HashSet<String>>,
    /// Each repository's `main` as the tracker last read it (DJ77, [`mainhealth`]), kept in
    /// [`mainhealth::MAIN_HEALTH_FILE`] under the runs root.
    main_health: Mutex<mainhealth::HealthMap>,
    /// Each repository's `main` read in flight. Not run state.
    main_checks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// One lock per repository that every read of its `main` takes. Not run state.
    main_reads: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// `[devjob] main_red_hold` (DJ77): whether a red `main` holds runs at all.
    main_red_hold: std::sync::atomic::AtomicBool,
    /// What a listed repository's red `main` adds (DJ87, [`knownred`]): its settings and locks.
    known_red: knownred::KnownRed,
    /// Who runs the cloud's Jobs ([`HostRuns::attach_cloud`]), when this bridge has a cloud.
    cloud_jobs: OnceLock<Arc<dyn CloudJobs>>,
    /// The run ids the cloud's Jobs carry, as its watcher last listed them
    /// ([`HostRuns::set_cloud_ids`]): a new run's id is none of them. Not run state.
    cloud_ids: Mutex<HashSet<String>>,
    /// Whether the last [`HostRuns::cloud_image_wait`] had queued cloud runs wait for the first
    /// image smoke. Not run state: a restart scans once again.
    image_wait: Mutex<Option<bool>>,
    /// Who runs `docker` and `lsof` for the disk housekeeping ([`HostRuns::attach_commands`]);
    /// the real commands until a test attaches its own.
    commands: OnceLock<Arc<dyn disk::Commands>>,
    /// Who reads each Claude account's usage ([`HostRuns::attach_usage`]). An account with no
    /// reader is not paced ([`pace`]).
    usage: Mutex<HashMap<PaceAccount, Arc<dyn UsageReader>>>,
    /// `[devjob] pace_five_hour_pct` and `pace_seven_day_pct`.
    pace_settings: Mutex<PaceSettings>,
    /// Each account's pacing hold and request clock. Not run state.
    pace: Mutex<PaceState>,
    /// One pacing decision at a time ([`HostRuns::pace_refresh`]): a start that comes while
    /// another caller's usage request is out waits for its answer rather than deciding blind.
    pace_flight: tokio::sync::Mutex<()>,
    /// Held runs a reactive hold's lift let go since the last pass: one "Runs resumed" push
    /// says how many.
    resumed: Mutex<Vec<String>>,
    /// Where Codex and Kimi authors get their launch material ([`HostRuns::attach_authors`]).
    /// Until it is attached nothing overflows and a `codex` or `kimi` start is refused.
    authors: OnceLock<Arc<dyn author::Authors>>,
    /// `[devjob] overflow_agents`, in order.
    overflow_agents: Mutex<Vec<author::Author>>,
    /// `[devjob] workflow_repos`: the repositories whose runs get the standing review and merge
    /// paragraph ([`review::WORKFLOW_PARAGRAPH`]).
    workflow_repos: Mutex<Vec<String>>,
    /// `[devjob] land_round_agent_minutes` (DJ76): a land round's agent time limit, on the cloud
    /// and on the Studio.
    land_round_agent_minutes: std::sync::atomic::AtomicU64,
    /// `[devjob] merge_base_every_hours` (DJ81): how often a running round is told to merge its
    /// moved base; 0 never.
    merge_base_every_hours: std::sync::atomic::AtomicU64,
    /// The checks of whether a running round's base moved ([`mergebase`]).
    merge_steers: Mutex<mergebase::MergeSteers>,
    /// The merge deny list (`[devjob.cloud] merge_deny`, with its defaults): a repository on it
    /// never merges ([`RunRecord::merges`]).
    merge_deny: Mutex<Vec<String>>,
    /// The cloud's own overflow (DJ45): its agents, which of them a failed credential has put
    /// out of use, and the "Run started on" pushes waiting for their Job.
    cloud_overflow: Mutex<CloudOverflow>,
    /// The cloud's pools (DJ55), `main` first ([`HostRuns::set_cloud_pools`]). One `main` until
    /// the cloud attaches its list.
    cloud_pools: Mutex<Vec<CloudPoolInfo>>,
}

/// The cloud's overflow state ([`HostRuns::set_cloud_overflow`]).
struct CloudOverflow {
    /// `[devjob.cloud] overflow_agents`, in order.
    agents: Vec<author::Author>,
    /// `credential_retry_minutes`, in milliseconds.
    retry_ms: u64,
    /// A run fixed to Codex or Kimi by a cloud slot, and why it overflowed: its "Run started on"
    /// push, sent once its Job is made ([`HostRuns::cloud_job_started`]).
    started: HashMap<String, Option<String>>,
}

impl Default for CloudOverflow {
    fn default() -> Self {
        CloudOverflow {
            agents: vec![author::Author::Codex, author::Author::Kimi],
            retry_ms: author::DEFAULT_CREDENTIAL_RETRY_MINUTES * 60_000,
            started: HashMap::new(),
        }
    }
}

/// What [`HostRuns::cloud_credential_failed`] did.
#[derive(Debug, Clone)]
pub struct CredentialFailed {
    /// The run that owns the Job, as written.
    pub record: RunRecord,
    /// The run never started and went back to the queue: no report is written for the Job.
    pub requeued: bool,
    /// The agent was in use until now: the one push says which credential failed.
    pub first: bool,
    /// Until when the agent is passed over in the cloud.
    pub until_ms: u64,
    /// The pool whose Secret failed: the agent sits out that pool alone (DJ55).
    pub pool: String,
}

/// How a cloud run's Job was stopped ([`CloudJobs::cancel`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudCancel {
    /// It had not started: deleted, nothing ran and nothing is reported.
    Deleted,
    /// It was running: ended through its deadline; the cloud's watcher reports it.
    Stopping,
}

/// The cloud's Jobs, as the run record needs them: only stopping one. Everything else a cloud
/// run's Job does (its creation, its report) the cloud's watcher drives. A test's fake, or the
/// cloud host's [`crate::devjob::DevJobs`].
pub trait CloudJobs: Send + Sync {
    fn cancel<'a>(
        &'a self,
        job: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<CloudCancel, String>> + Send + 'a>>;

    /// Put one message into the run's mailbox ConfigMap ([`mailbox::config_map_name`]) as the
    /// key `key`, creating the ConfigMap when it is missing.
    fn steer<'a>(
        &'a self,
        run_id: &'a str,
        key: &'a str,
        body: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        let _ = (run_id, key, body);
        Box::pin(async { Err("this cloud takes no messages".to_string()) })
    }

    /// The agent a cloud run that names none runs.
    fn default_agent(&self) -> devjob::Agent {
        devjob::Agent::Claude
    }

    /// Wake the cloud's watcher: a run it may take has changed (a hold lifted, a reply).
    fn wake(&self) {}
}

/// What [`HostRuns::reply_to`] did.
#[derive(Debug, Clone)]
pub struct ReplyOutcome {
    /// The run, after the reply.
    pub record: RunRecord,
    /// The message, when the run was running and the text was queued as one; `None` when it
    /// started a round.
    pub message: Option<RunMessage>,
    /// Why the cloud did not take the message, when it did not (it then waits for the next
    /// round).
    pub cloud_error: Option<String>,
    /// The reply was held for the run's start review ([`RunRecord::pending_reply`]): no round
    /// was queued, and it goes with the findings.
    pub held_for_review: bool,
}

impl ReplyOutcome {
    /// What the caller is told about delivery; `None` for a round.
    pub fn delivery(&self) -> Option<String> {
        if self.held_for_review {
            return Some(review::REPLY_HELD_TEXT.to_string());
        }
        let m = self.message.as_ref()?;
        Some(match (m.channel.as_str(), &self.cloud_error) {
            (mailbox::CHANNEL_TOOL_CALL, _) if self.record.on_cloud() => format!(
                "Message {} queued for delivery after the agent's current tool call. On the \
                 cloud the pod sees it once Kubernetes refreshes the mounted ConfigMap (about a \
                 minute). devjob_status shows delivered_at once the agent has it.",
                m.id
            ),
            (mailbox::CHANNEL_TOOL_CALL, _) => format!(
                "Message {} queued for delivery after the agent's current tool call. \
                 devjob_status shows delivered_at once the agent has it.",
                m.id
            ),
            (_, Some(e)) => format!(
                "Message {} queued for the next round only: the cloud did not take it ({e}). \
                 It goes at the head of the run's next round.",
                m.id
            ),
            _ => format!(
                "Message {} queued for the next round only: this run's agent cannot take a \
                 message while it runs (no steer hook for it). It goes at the head of the run's \
                 next round.",
                m.id
            ),
        })
    }
}

/// The messages carried into round `n` reached the agent when that round started, at `at`.
fn delivered_with_round(r: &mut RunRecord, n: u32, at: &str) {
    for m in r.messages.iter_mut() {
        if m.carried_to_round == Some(n) && m.delivered_at.is_none() {
            m.delivered_at = Some(at.to_string());
        }
    }
}

/// Copy delivery times `marks` (message id to when) into the waiting messages of `r`.
fn apply_marks(r: &mut RunRecord, marks: &BTreeMap<String, String>) {
    for m in r.messages.iter_mut().filter(|m| m.waiting()) {
        if let Some(at) = marks.get(&m.id) {
            m.delivered_at = Some(at.clone());
        }
    }
}

/// The lines a report carries when messages sent while its round ran never reached the agent;
/// `None` when every one did. The bridge's own message to merge the base is not one of them: the
/// next round starts with that merge.
pub fn undelivered_note(r: &RunRecord) -> Option<String> {
    let waiting: Vec<&RunMessage> = r
        .messages
        .iter()
        .filter(|m| m.waiting() && !m.merge_base)
        .collect();
    if waiting.is_empty() {
        return None;
    }
    let mut s = format!(
        "UNDELIVERED MESSAGES: {} message{} Jeremy sent while this round ran never reached the \
         agent. A reply puts {} at the head of the next round.",
        waiting.len(),
        if waiting.len() == 1 { "" } else { "s" },
        if waiting.len() == 1 { "it" } else { "them" },
    );
    for m in waiting {
        let one: String = m.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let short: String = one.chars().take(200).collect();
        let more = if short.len() < one.len() { "…" } else { "" };
        s.push_str(&format!(
            "\n- {} (queued {}): {short}{more}",
            m.id, m.queued_at
        ));
    }
    Some(s)
}

/// `report` with [`undelivered_note`] where it is seen: first, unless the report's own first
/// line asks Jeremy something (`NEEDS YOU:`, `AWAITING MERGE:`), which keeps its place and the
/// note goes last.
pub fn with_undelivered(report: String, r: &RunRecord) -> String {
    let Some(note) = undelivered_note(r) else {
        return report;
    };
    let first = first_line(&report);
    if first.starts_with(NEEDS_YOU_PREFIX) || first.starts_with(AWAITING_MERGE_PREFIX) {
        format!("{}\n\n{note}\n", report.trim_end())
    } else {
        format!("{note}\n\n{report}")
    }
}

/// How a cloud run's Job ended, once its report is written ([`HostRuns::cloud_ended`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudEnd {
    /// The Job's name.
    pub job: String,
    /// The run's status from the report: `reported`, `failed` or `cancelled`.
    pub status: RunStatus,
    /// The report's path under the notes directory.
    pub report_path: Option<String>,
    /// The Job the run continues as from its checkpoint, when it hit its time limit.
    pub continued_as: Option<String>,
    pub error: Option<String>,
    /// What the leak check found in the answer to a review ([`HostRuns::cloud_report_marks`]).
    pub leaks: Vec<String>,
    /// The Job's report names no pull request: it pushed no work, so there is nothing to
    /// review yet ([`RunRecord::starts_review`]).
    pub no_work: bool,
    /// The pull request the Job's report names (its `pull_request`), when it names one: a run
    /// that merges and ended with it still open is due a land check ([`land`]).
    pub pull_request: Option<String>,
    /// Why the Job's work needs a normal round, when it says so (DJ76): it stopped at its agent
    /// time limit without continuing, or its agent's report says `needs a normal round`. Only a
    /// land round acts on it: its next round is then a normal one ([`land::AUTO_HANDOFF`]).
    pub wants_normal_round: Option<String>,
    /// With [`Self::wants_normal_round`] for a Job stopped at its budget: the commit its agent's
    /// unfinished work was saved at, as the checkpoint check accepted it. The normal round is
    /// told to start from that commit, and from no other.
    pub handoff_checkpoint: Option<String>,
    /// The checks the Job's agent said its only failures were, on `main` too (DJ77): its report
    /// has a [`mainhealth::BLOCKED_PREFIX`] line. A reported end then waits for `main`.
    pub blocked_main_red: Option<Vec<String>>,
}

impl std::fmt::Debug for HostRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostRuns")
            .field("root", &self.settings.root)
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl HostRuns {
    pub fn new(
        settings: HostRunSettings,
        notes_root: PathBuf,
        launcher: Arc<dyn Launcher>,
        forge: Arc<dyn Forge>,
    ) -> HostRuns {
        let health = mainhealth::load(&settings.root.join(mainhealth::MAIN_HEALTH_FILE));
        HostRuns {
            settings,
            notes_root,
            launcher,
            forge,
            sink: OnceLock::new(),
            gate: Mutex::new(()),
            wake: tokio::sync::Notify::new(),
            house: Mutex::new(Housekeeping::default()),
            last_lines: work::LastLines::default(),
            unarchived: Mutex::new(HashSet::new()),
            reviewer: OnceLock::new(),
            reviewing: Mutex::new(HashSet::new()),
            merge_checks: Mutex::new(HashMap::new()),
            attention_check: Mutex::new(None),
            land_checks: Mutex::new(HashMap::new()),
            land_seen: Mutex::new(HashSet::new()),
            main_health: Mutex::new(health),
            main_checks: Mutex::new(HashMap::new()),
            main_reads: Mutex::new(HashMap::new()),
            main_red_hold: std::sync::atomic::AtomicBool::new(true),
            known_red: knownred::KnownRed::default(),
            cloud_jobs: OnceLock::new(),
            cloud_ids: Mutex::new(HashSet::new()),
            image_wait: Mutex::new(None),
            commands: OnceLock::new(),
            usage: Mutex::new(HashMap::new()),
            pace_settings: Mutex::new(PaceSettings::default()),
            pace: Mutex::new(PaceState::default()),
            pace_flight: tokio::sync::Mutex::new(()),
            resumed: Mutex::new(Vec::new()),
            authors: OnceLock::new(),
            overflow_agents: Mutex::new(vec![author::Author::Codex, author::Author::Kimi]),
            merge_base_every_hours: std::sync::atomic::AtomicU64::new(
                mergebase::DEFAULT_MERGE_BASE_EVERY_HOURS,
            ),
            merge_steers: Mutex::default(),
            land_round_agent_minutes: std::sync::atomic::AtomicU64::new(
                land::DEFAULT_LAND_ROUND_AGENT_MINUTES,
            ),
            workflow_repos: Mutex::new(
                review::DEFAULT_WORKFLOW_REPOS
                    .iter()
                    .map(|r| r.to_string())
                    .collect(),
            ),
            merge_deny: Mutex::new(
                crate::devjob::cloud::DEFAULT_MERGE_DENY
                    .iter()
                    .map(|r| r.to_string())
                    .collect(),
            ),
            cloud_overflow: Mutex::new(CloudOverflow::default()),
            cloud_pools: Mutex::new(vec![CloudPoolInfo::default()]),
        }
    }

    /// The cloud's pools, `main` first (DJ55). An empty list leaves the one `main` it had.
    pub fn set_cloud_pools(&self, pools: Vec<CloudPoolInfo>) {
        if !pools.is_empty() {
            *lock(&self.cloud_pools) = pools;
        }
    }

    /// The cloud's pools, `main` first.
    pub fn cloud_pools(&self) -> Vec<CloudPoolInfo> {
        lock(&self.cloud_pools).clone()
    }

    /// Whether pool `pool`'s usage limit hold is on at `now`: a run it holds, or the hold it
    /// keeps until its reset once another pool took its held runs.
    pub fn cloud_pool_held(&self, pool: &str, now: u64) -> bool {
        let runs = self.runs();
        self.pool_held_in(&runs, pool, now)
    }

    fn pool_held_in(&self, runs: &[(PathBuf, RunRecord)], pool: &str, now: u64) -> bool {
        runs.iter()
            .any(|(_, r)| r.holds_pool(pool) || left_hold_until(r, pool).is_some_and(|t| t > now))
    }

    /// When pool `pool`'s hold ends, as far as is known: the latest `resume_at` of its held
    /// runs, else the reset it keeps. `None` when it is not held or no reset is known.
    pub fn cloud_pool_resume_at(&self, pool: &str, now: u64) -> Option<String> {
        let runs = self.runs();
        if !self.pool_held_in(&runs, pool, now) {
            return None;
        }
        self.resume_at_in(&runs, pool, now)
    }

    fn resume_at_in(&self, runs: &[(PathBuf, RunRecord)], pool: &str, now: u64) -> Option<String> {
        runs.iter()
            .filter(|(_, r)| r.holds_pool(pool))
            .filter_map(|(_, r)| ms_opt(&r.resume_at))
            .chain(
                runs.iter()
                    .filter_map(|(_, r)| left_hold_until(r, pool))
                    .filter(|&t| t > now),
            )
            .max()
            .map(rfc)
    }

    /// Every pool's `land_rounds_only` trial (DJ74, [`trial::pool_trial_json`]), from one read
    /// of the runs, for `devjob_list`'s pool lines: `pools` as (name, slots, reserved, since),
    /// each from its own trial's start.
    pub fn cloud_pool_trials(
        &self,
        pools: &[(String, usize, bool, u64)],
        now: u64,
    ) -> HashMap<String, serde_json::Value> {
        let runs: Vec<RunRecord> = self.runs().into_iter().map(|(_, r)| r).collect();
        pools
            .iter()
            .map(|(name, slots, reserved, since)| {
                (
                    name.clone(),
                    trial::pool_trial_json(&runs, name, *slots, *reserved, *since, now),
                )
            })
            .collect()
    }

    /// Every pool's hold, its `resume_at` and its pinned runs still queued, from one read of
    /// the runs, for `devjob_list`'s pool lines.
    pub fn cloud_pool_states(&self, now: u64) -> HashMap<String, CloudPoolState> {
        let runs = self.runs();
        self.cloud_pools()
            .into_iter()
            .map(|p| {
                let held = self.pool_held_in(&runs, &p.name, now);
                let resume_at = held
                    .then(|| self.resume_at_in(&runs, &p.name, now))
                    .flatten();
                let pinned_waiting = runs
                    .iter()
                    .filter(|(_, r)| {
                        r.status == RunStatus::Queued
                            && r.cloud.as_ref().and_then(|c| c.pinned_pool.as_deref())
                                == Some(p.name.as_str())
                    })
                    .count();
                (
                    p.name,
                    CloudPoolState {
                        held,
                        resume_at,
                        pinned_waiting,
                    },
                )
            })
            .collect()
    }

    /// Where Codex and Kimi authors get their launch material. Once; a later call is ignored.
    pub fn attach_authors(&self, a: Arc<dyn author::Authors>) {
        let _ = self.authors.set(a);
    }

    /// `[devjob] workflow_repos`.
    pub fn set_workflow_repos(&self, repos: Vec<String>) {
        *lock(&self.workflow_repos) = repos;
    }

    /// `[devjob] land_round_agent_minutes`.
    pub fn set_land_round_agent_minutes(&self, minutes: u64) {
        self.land_round_agent_minutes
            .store(minutes, std::sync::atomic::Ordering::Relaxed);
    }

    /// `[devjob] land_round_agent_minutes`, as set: a land round's agent time limit.
    pub fn land_round_agent_minutes(&self) -> u64 {
        self.land_round_agent_minutes
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// `[devjob] workflow_repos`, as set.
    pub fn workflow_repos(&self) -> Vec<String> {
        lock(&self.workflow_repos).clone()
    }

    /// `[devjob.cloud] merge_deny`, defaults included. Until it is set,
    /// [`crate::devjob::cloud::DEFAULT_MERGE_DENY`].
    pub fn set_merge_deny(&self, deny: Vec<String>) {
        *lock(&self.merge_deny) = deny;
    }

    /// ONE MERGE DECISION for every run recorded before the bridge stored one (0.244.0): a
    /// Studio (or `any`) record with no `merges` is decided by [`review::decide_merges_by`],
    /// exactly as a start decides, from what the record still holds: its repository, the start's
    /// `merge` when the record kept it (a cloud part's), the draft's `devjob-merge` when the
    /// draft is still in the vault, the section it was served (`section.md`, else the draft's),
    /// and the current `workflow_repos` and deny list. The decision is written back under the
    /// record's lock, so it is made once; a record that holds the field, `false` included, is
    /// never touched. A cloud run's merge stays with its Job. Called once at startup, before
    /// the watcher and the server, so nothing reads such a record first. Returns each run
    /// decided, its decision and the source that decided.
    pub fn decide_old_merges(&self) -> Vec<(String, bool, &'static str)> {
        let workflow = self.workflow_repos();
        let deny = lock(&self.merge_deny).clone();
        let mut decided = Vec::new();
        for (dir, rec) in self.runs() {
            if rec.host == RunHost::Cloud || stores_merges(&dir) != Ok(false) {
                continue;
            }
            let draft = rec
                .prompt_path
                .as_deref()
                .and_then(|p| std::fs::read_to_string(self.notes_root.join(p)).ok());
            let section = std::fs::read_to_string(dir.join(SECTION_MD))
                .ok()
                .or_else(|| draft.as_deref().and_then(prompt_section))
                .unwrap_or_default();
            let (merges, by) = review::decide_merges_by(
                &rec.repo,
                rec.cloud.as_ref().and_then(|c| c.merge),
                draft
                    .as_deref()
                    .is_some_and(crate::devjob::cloud::draft_merge),
                &section,
                review::in_workflow(&rec.repo, &workflow),
                &deny,
            );
            match store_merges_once(&dir, merges) {
                Ok(true) => {
                    eprintln!(
                        "jesse-bridge: hostrun MERGES {} repo={} merges={merges} by={by} \
                         (recorded before the bridge stored a merge decision; decided on load)",
                        rec.run_id, rec.repo
                    );
                    decided.push((rec.run_id, merges, by));
                }
                Ok(false) => {}
                Err(e) => eprintln!("jesse-bridge: hostrun {}: {e}", rec.run_id),
            }
        }
        decided
    }

    /// `[devjob] overflow_agents`.
    pub fn set_overflow_agents(&self, agents: Vec<author::Author>) {
        *lock(&self.overflow_agents) = agents;
    }

    /// `[devjob.cloud] overflow_agents` (default the Studio's) and `credential_retry_minutes`
    /// (DJ45): who a held cloud `any` run overflows to, and how long an agent whose cloud
    /// credential failed is passed over.
    pub fn set_cloud_overflow(&self, agents: Vec<author::Author>, credential_retry_minutes: u64) {
        let mut c = lock(&self.cloud_overflow);
        c.agents = agents;
        c.retry_ms = credential_retry_minutes.saturating_mul(60_000);
    }

    /// What a cloud run asks to author it, the same as a Studio run's ([`author::CloudChoice`]):
    /// the start's `agent` (on `part`), else the draft's `devjob-agent:`, else `any`, or the
    /// fixed agent a bridge's `[devjob] default_agent` names when it is not Claude. Gemini is
    /// the cloud's own: it stays on `part` and fixes no [`author::Author`].
    fn cloud_agent(
        &self,
        part: &mut CloudPart,
        prompt_path: Option<&str>,
        draft: Option<&str>,
    ) -> Result<Option<author::AgentChoice>, Refusal> {
        let asked = match part.agent.as_deref().map(str::trim) {
            Some(a) if !a.is_empty() => {
                Some(author::CloudChoice::parse(a).map_err(Refusal::Invalid)?)
            }
            _ => match (prompt_path, draft) {
                (Some(p), Some(src)) => {
                    author::draft_cloud_agent(p, src).map_err(Refusal::Invalid)?
                }
                _ => None,
            },
        };
        let asked =
            asked.unwrap_or_else(|| match self.cloud_jobs.get().map(|c| c.default_agent()) {
                Some(devjob::Agent::Codex) => {
                    author::CloudChoice::Choice(author::AgentChoice::Codex)
                }
                Some(devjob::Agent::Kimi) => author::CloudChoice::Choice(author::AgentChoice::Kimi),
                Some(devjob::Agent::Gemini) => author::CloudChoice::Gemini,
                Some(devjob::Agent::Claude) | None => {
                    author::CloudChoice::Choice(author::AgentChoice::Any)
                }
            });
        Ok(match asked {
            author::CloudChoice::Gemini => {
                part.agent = Some("gemini".into());
                None
            }
            author::CloudChoice::Choice(c) => Some(c),
        })
    }

    /// Who runs `docker` and `lsof` ([`disk::Commands`]). Once; a later call is ignored.
    pub fn attach_commands(&self, c: Arc<dyn disk::Commands>) {
        let _ = self.commands.set(c);
    }

    fn commands(&self) -> Arc<dyn disk::Commands> {
        self.commands
            .get_or_init(|| Arc::new(disk::RealCommands))
            .clone()
    }

    /// The real service: launchd and `gh`.
    pub fn production(settings: HostRunSettings, notes_root: PathBuf) -> HostRuns {
        HostRuns::new(
            settings,
            notes_root,
            Arc::new(sys::Launchctl::default()),
            Arc::new(sys::GhForge),
        )
    }

    /// Where reports go. Until this is called finished rounds wait, unreported.
    pub fn attach(&self, sink: RunSink) {
        let _ = self.sink.set(sink);
        self.wake.notify_one();
    }

    pub fn notes_root(&self) -> &Path {
        &self.notes_root
    }

    /// Who reviews. Until this is called a start with a reviewer, and every review, is refused.
    pub fn attach_reviewer(&self, reviewer: Arc<dyn Reviewer>) {
        let _ = self.reviewer.set(reviewer);
    }

    /// Who reviews a new run, in order: the start's `reviewer`, else the draft's
    /// `devjob-reviewer:`, else `[hostrun] default_reviewers`. `none` is no review. An id the
    /// start or the draft named is checked and refused when it cannot review; a default one that
    /// cannot is replaced by its fallback, and with none it stays the run's reviewer (DJ48: a
    /// run is never unreviewed because a default was down), so its review fails, is retried and
    /// then asks Jeremy. [`HostRuns::start`] refuses a resolution with no reviewer at all.
    fn resolve_reviewers(
        &self,
        start: Option<&review::ReviewerArg>,
        draft: Option<&review::ReviewerArg>,
    ) -> Result<Picked, Refusal> {
        let mut choice = review::choose(start).map_err(Refusal::Invalid)?;
        if choice == review::ReviewerChoice::Unset {
            choice = review::choose(draft).map_err(Refusal::Invalid)?;
        }
        let mut picked = Picked {
            infos: Vec::new(),
            skipped: Vec::new(),
            substituted: Vec::new(),
            source: review::SOURCE_DEFAULT,
        };
        match choice {
            review::ReviewerChoice::Off => picked.source = review::SOURCE_NONE,
            review::ReviewerChoice::Ids(ids) => {
                picked.source = review::SOURCE_EXPLICIT;
                for id in ids {
                    let info = self.check_reviewer(&id).map_err(Refusal::Invalid)?;
                    if picked.infos.iter().any(|x| x.id == info.id) {
                        return Err(Refusal::Invalid(format!(
                            "reviewer {:?} is named twice",
                            info.id
                        )));
                    }
                    picked.infos.push(info);
                }
            }
            review::ReviewerChoice::Unset => {
                // A default that cannot review is replaced by its own fallback. When one has
                // none that can, the defaults stay the run's reviewers as written: no run goes
                // unreviewed, and the review itself retries, then asks Jeremy, if they are still
                // down when it runs.
                let d = self.resolve_defaults();
                if d.skipped.is_empty() {
                    if !d.substituted.is_empty() {
                        picked.source = review::SOURCE_FALLBACK;
                    }
                    picked.infos = d.infos;
                    picked.substituted = d.substituted;
                } else {
                    let mut seen: Vec<String> = Vec::new();
                    for id in self
                        .settings
                        .default_reviewers
                        .iter()
                        .take(review::MAX_REVIEWERS)
                    {
                        let id = id.trim().to_string();
                        if seen.contains(&id) {
                            continue;
                        }
                        seen.push(id.clone());
                        picked.infos.push(match self.check_reviewer(&id) {
                            Ok(info) => info,
                            Err(_) => ReviewerInfo {
                                label: id.clone(),
                                id,
                                harness: String::new(),
                            },
                        });
                    }
                }
            }
        }
        Ok(picked)
    }

    /// `[hostrun] default_reviewers` as they stand now, each down one replaced by the first of
    /// `fallback_reviewers` that can review and is not already on the run
    /// ([`review::resolve_defaults`]).
    fn resolve_defaults(&self) -> review::DefaultPick<ReviewerInfo> {
        review::resolve_defaults(
            &self.settings.default_reviewers,
            &self.settings.fallback_reviewers,
            |id| self.check_reviewer(id),
            |i: &ReviewerInfo| i.id.as_str(),
        )
    }

    /// [`Reviewer::check`], or the refusal when no reviewer is attached.
    fn check_reviewer(&self, id: &str) -> Result<ReviewerInfo, String> {
        if !review::valid_reviewer_id(id.trim()) {
            return Err(format!("reviewer {id:?} is not a model id"));
        }
        match self.reviewer.get() {
            Some(r) => r.check(id.trim()),
            None => Err("this bridge has no reviewer attached".into()),
        }
    }

    /// Wake the watcher for a pass now.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    fn runs(&self) -> Vec<(PathBuf, RunRecord)> {
        scan_runs(&self.settings.runs_dir()).0
    }

    /// The directory of the run record that owns cloud Job `job` ([`RunRecord::owns_job`]), where
    /// the cloud watcher keeps that Job's full log.
    pub fn cloud_job_dir(&self, job: &str) -> Option<PathBuf> {
        self.runs()
            .into_iter()
            .find(|(_, r)| r.owns_job(job))
            .map(|(dir, _)| dir)
    }

    /// One run's record.
    pub fn get(&self, run_id: &str) -> Option<RunRecord> {
        if !valid_run_id(run_id) {
            return None;
        }
        read_run(&self.settings.run_dir(run_id)).ok()
    }

    /// The live run (queued, running, needs you) of a strand item, if any.
    pub fn live_run_of(&self, strand: &str, item_id: &str) -> Option<RunRecord> {
        self.runs()
            .into_iter()
            .map(|(_, r)| r)
            .rfind(|r| r.step() == Some((strand, item_id)) && r.status.is_live())
    }

    /// Add `note` to the end of a queued run's prompt, before its first round renders
    /// `prompt.md` from it: an alert that resolved while its run waited ([`crate::alerts`]).
    /// `Ok(false)`, with nothing written, for a run that has started or is not queued. Under the
    /// gate, which the pump holds while it starts runs, so the note is in or the run started.
    pub fn add_to_queued_prompt(&self, run_id: &str, note: &str) -> Result<bool, String> {
        if !valid_run_id(run_id) {
            return Ok(false);
        }
        let dir = self.settings.run_dir(run_id);
        let _gate = lock(&self.gate);
        let Ok(rec) = read_run(&dir) else {
            return Ok(false);
        };
        let first_round_waiting = rec.rounds.len() == 1
            && rec.rounds[0].started_at.is_none()
            && !dir.join(PROMPT_MD).exists();
        if rec.status != RunStatus::Queued || !first_round_waiting {
            return Ok(false);
        }
        let mut section = std::fs::read_to_string(dir.join(SECTION_MD))
            .map_err(|e| format!("could not read section.md: {e}"))?;
        section.push_str(note);
        write_atomic(&dir.join(SECTION_MD), section.as_bytes())
            .map_err(|e| format!("could not write section.md: {e}"))?;
        Ok(true)
    }

    /// Runs of a strand that are running, need Jeremy or are paused for the usage limit.
    pub fn active_count(&self, strand: &str) -> u32 {
        self.runs()
            .iter()
            .filter(|(_, r)| r.strand.as_deref() == Some(strand) && r.status.is_active())
            .count() as u32
    }

    /// Create a run, queued, and try to start it. The caller wakes the watcher and sends the
    /// start turn ([`HostRuns::start`] does both).
    pub fn create(&self, req: &StartRequest) -> Result<StartedRun, Refusal> {
        self.create_on(req, None)
    }

    /// [`HostRuns::create`], for the Studio (`cloud` `None`) or the cloud (`cloud` holds what
    /// the start asked of it). One path for both: the same checks, the same run id, the same
    /// queue. The cloud adds only its own two: no `local/` repository, and a draft must say
    /// `devjob-host: cloud` or `any`. A cloud run waits for a cloud slot
    /// ([`HostRuns::take_for_cloud`]); a Studio run whose draft says `any` may take either.
    pub fn create_on(
        &self,
        req: &StartRequest,
        cloud: Option<CloudPart>,
    ) -> Result<StartedRun, Refusal> {
        self.create_as(req, cloud, None)
    }

    /// [`HostRuns::create_on`], with the agent the start asked to author the run (`agent` on
    /// `devjob_start`); `None` leaves it to the draft's `devjob-agent:`, else `any`. A Studio
    /// run only: a cloud run's agent is the cloud's own. On both hosts a run on a repository
    /// that is not `local/` must have a reviewer: `none`, or a resolution with none at all, is
    /// refused (DJ48: every change is reviewed).
    pub fn create_as(
        &self,
        req: &StartRequest,
        cloud: Option<CloudPart>,
        agent: Option<author::AgentChoice>,
    ) -> Result<StartedRun, Refusal> {
        let claude = self
            .settings
            .claude_path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.settings.claude.clone());
        let (
            base,
            repo,
            prompt_for,
            branch_text,
            model,
            step,
            prompt_path,
            draft_reviewer,
            draft_priority,
        ) = match &req.kind {
            StartKind::Item {
                strand,
                item_id,
                repo,
                scheduled,
            } => {
                let opt_in = if *scheduled {
                    OptIn::Schedule
                } else {
                    OptIn::RequestOrLocal {
                        repo: repo.as_deref(),
                    }
                };
                let item = studio_item(&self.notes_root, strand, item_id, opt_in)
                    .map_err(Refusal::Invalid)?;
                (
                    item.item_id.clone(),
                    item.repo.clone(),
                    item.section.clone(),
                    Some(item.item_text.clone()),
                    item.model.clone(),
                    Some((item.strand.clone(), item.item_id.clone())),
                    Some(item.prompt_path.clone()),
                    item.reviewer.clone(),
                    item.priority,
                )
            }
            StartKind::Draft { draft, repo, item } => {
                let d = studio_draft_or_local(&self.notes_root, draft, repo.as_deref())
                    .map_err(Refusal::Invalid)?;
                let step = checked_step(&self.notes_root, item.as_ref())?;
                (
                    format!("s-{}", d.slug),
                    d.repo,
                    d.section,
                    None,
                    d.model,
                    step,
                    Some(d.prompt_path),
                    d.reviewer,
                    d.priority,
                )
            }
            StartKind::Free {
                repo,
                prompt,
                slug,
                model,
                item,
            } => {
                // A free prompt that names no repository goes to `local/<branch_slug>`.
                let repo = if repo.trim().is_empty() && valid_slug(slug) {
                    local_repo(slug).unwrap_or_default()
                } else {
                    repo.clone()
                };
                if !valid_repo(&repo) {
                    return Err(Refusal::Invalid(format!("repo {repo:?} is not owner/name")));
                }
                if prompt.trim().is_empty() {
                    return Err(Refusal::Invalid("prompt is empty".into()));
                }
                if prompt.len() > devjob::MAX_PROMPT_BYTES {
                    return Err(Refusal::Invalid(format!(
                        "prompt is {} bytes; the most is {}",
                        prompt.len(),
                        devjob::MAX_PROMPT_BYTES
                    )));
                }
                if !valid_slug(slug) {
                    return Err(Refusal::Invalid(format!(
                        "branch_slug {slug:?} must be lowercase letters, digits and hyphens"
                    )));
                }
                let step = checked_step(&self.notes_root, item.as_ref())?;
                (
                    format!("s-{slug}"),
                    repo,
                    prompt.clone(),
                    None,
                    model.clone(),
                    step,
                    None,
                    None,
                    None,
                )
            }
        };
        // Where it may execute. A draft is read once more here for its `devjob-host`.
        let draft_host = prompt_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(self.notes_root.join(p)).ok())
            .map(|src| (crate::devjob::cloud::DraftHost::of(&src), src));
        let host = match (&cloud, &draft_host) {
            (Some(_), _) => RunHost::Cloud,
            (None, Some((h, _))) if h.drains_to_cloud() => RunHost::Any,
            (None, _) => RunHost::Studio,
        };
        if cloud.is_some() {
            if is_local_repo(&repo) {
                return Err(Refusal::Invalid(devjob::LOCAL_ONLY_STUDIO.into()));
            }
            cloud_opt_in(
                prompt_path.as_deref(),
                draft_host.as_ref().map(|(_, src)| src.as_str()),
            )
            .map_err(Refusal::Invalid)?;
        }
        // Who authors it ([`author`]): the start's `agent`, else the draft's `devjob-agent:`,
        // else `any`. A cloud run reads them the same way (DJ45), with `gemini` allowed, which
        // only the cloud runs; a cloud start's `agent` is on its cloud part.
        let mut cloud = cloud;
        let agent = match (&mut cloud, agent) {
            (Some(part), _) => self.cloud_agent(
                part,
                prompt_path.as_deref(),
                draft_host.as_ref().map(|(_, src)| src.as_str()),
            )?,
            (None, Some(a)) => Some(a),
            (None, None) => match (&prompt_path, &draft_host) {
                (Some(p), Some((_, src))) => {
                    author::draft_agent(p, src).map_err(Refusal::Invalid)?
                }
                _ => None,
            },
        };
        let fixed = agent.and_then(author::AgentChoice::fixed);
        // A cloud author's credential is the cluster's, never this bridge's: only a Studio
        // author's kit is checked here.
        if let Some(a) = fixed.filter(|a| *a != author::Author::Claude && cloud.is_none()) {
            let kits = self.authors.get().ok_or_else(|| {
                Refusal::Invalid(format!(
                    "agent {}: this bridge has no author agents attached",
                    a.id()
                ))
            })?;
            kits.kit(a)
                .map_err(|e| Refusal::Invalid(format!("agent {}: {e}", a.id())))?;
        }
        // A REVIEWED run: the reviewers are resolved and checked now, before anything is
        // created ([`HostRuns::resolve_reviewers`]).
        let focus = review::checked_focus(req.review_focus.as_deref())
            .map_err(|e| Refusal::Invalid(format!("review_{e}")))?;
        let picked = self.resolve_reviewers(req.reviewer.as_ref(), draft_reviewer.as_ref())?;
        // EVERY CHANGE IS REVIEWED: a run on a repository with pull requests has a reviewer. A
        // `local/` repository has no pull request and keeps `none`.
        if !is_local_repo(&repo) && !self.settings.may_start_unreviewed() {
            if picked.source == review::SOURCE_NONE {
                return Err(Refusal::Invalid(format!(
                    "reviewer \"none\" is refused for {repo}: every change to a repository \
                     with pull requests is reviewed. Leave reviewer unset for the default, or \
                     name one."
                )));
            }
            if picked.infos.is_empty() {
                return Err(Refusal::Invalid(format!(
                    "no reviewer for {repo}: every change to a repository with pull requests \
                     is reviewed, and [hostrun] default_reviewers is empty. Name a reviewer, or \
                     set default_reviewers."
                )));
            }
        }
        // An author never reviews its own run: naming it is refused.
        if let Some(a) = fixed.filter(|a| *a != author::Author::Claude) {
            if picked.source == review::SOURCE_EXPLICIT {
                if let Some(me) = picked
                    .infos
                    .iter()
                    .find(|i| author::author_of_reviewer(&i.id, &i.harness) == Some(a))
                {
                    return Err(Refusal::Invalid(format!(
                        "reviewer {:?} is {}, the run's own author: an author never reviews its \
                         own run. Name another reviewer, or another agent",
                        me.id,
                        a.label()
                    )));
                }
            }
        }
        if picked.infos.is_empty() && picked.skipped.is_empty() && focus.is_some() {
            return Err(Refusal::Invalid(
                "review_focus needs a reviewer: pass reviewer too".into(),
            ));
        }
        // The repository's env file must be readable now; the runner reads it again at each
        // round. Its contents are dropped here: only the path is recorded.
        let env_file = match &cloud {
            Some(_) => None,
            None => self.settings.env_file(&repo).map(Path::to_path_buf),
        };
        if let Some(p) = &env_file {
            read_env_file(p).map_err(|e| Refusal::Invalid(format!("{repo}: {e}")))?;
        }
        // ONE MERGE DECISION, made here and never again: the review round tells the run by it.
        let merges = review::decide_merges(
            &repo,
            req.merge.or(cloud.as_ref().and_then(|c| c.merge)),
            draft_host
                .as_ref()
                .is_some_and(|(_, src)| crate::devjob::cloud::draft_merge(src)),
            &prompt_for,
            review::in_workflow(&repo, &self.workflow_repos()),
            &lock(&self.merge_deny),
        );
        let _gate = lock(&self.gate);
        if let Some((strand, item_id)) = &step {
            if let Some(live) = self.live_run_of(strand, item_id) {
                if !req.again {
                    return Err(Refusal::Live(format!(
                        "{} is still {}. Start {} too?",
                        live.run_id,
                        live.status.label().replace('_', " "),
                        self.next_free_id(&base)
                    )));
                }
            }
        }
        let runs_dir = self.settings.runs_dir();
        let external = lock(&self.cloud_ids).clone();
        let run_id = allocate_run_id_except(&runs_dir, &base, |id| external.contains(id))
            .map_err(Refusal::Internal)?;
        let dir = runs_dir.join(&run_id);
        let now = rfc(now_ms());
        // A cloud run's branch is the one its Job pushes: `jesse/<slug>`.
        let branch = match (&cloud, &req.kind) {
            (None, _) => branch_name(&run_id, branch_text.as_deref()),
            (Some(_), StartKind::Free { slug, .. }) => format!("jesse/{slug}"),
            (Some(_), _) => format!(
                "jesse/{}",
                crate::devjob::cloud::cloud_slug(&run_id, branch_text.as_deref())
            ),
        };
        let rec = RunRecord {
            run_id: run_id.clone(),
            strand: step.as_ref().map(|s| s.0.clone()),
            item_id: step.as_ref().map(|s| s.1.clone()),
            start_turn: step.as_ref().map(|_| StartTurn::Due),
            prompt_path,
            item_text: branch_text.clone(),
            repo,
            branch,
            origin: req.origin.clone(),
            status: RunStatus::Queued,
            waiting_for: cloud.as_ref().map(|_| WAITING_CLOUD.to_string()),
            host,
            cloud: cloud.clone(),
            created_at: now.clone(),
            queued_at: Some(now.clone()),
            rounds: vec![Round {
                n: 1,
                queued_at: now,
                ..Round::default()
            }],
            model,
            claude,
            permission_mode: self.settings.permission_mode.clone(),
            cleanup: Cleanup {
                kept: true,
                ..Cleanup::default()
            },
            env_file: env_file.map(|p| p.to_string_lossy().into_owned()),
            reviewer: picked.infos.first().map(|r| r.id.clone()),
            reviewer_label: (!picked.infos.is_empty()).then(|| {
                picked
                    .infos
                    .iter()
                    .map(|r| r.label.as_str())
                    .collect::<Vec<_>>()
                    .join(" + ")
            }),
            reviewers: picked.infos.iter().map(|r| r.id.clone()).collect(),
            reviewer_labels: picked.infos.iter().map(|r| r.label.clone()).collect(),
            reviewers_source: Some(picked.source.to_string()),
            reviewers_skipped: picked.skipped.clone(),
            substituted: picked.substituted.clone(),
            review_focus: focus,
            priority: req.priority.or(draft_priority).unwrap_or_default(),
            // A start with `again` is Jeremy asking for it now: pacing does not hold it.
            pace_override: req.again,
            agent: agent.filter(|a| *a != author::AgentChoice::Any),
            merges,
            ..RunRecord::default()
        };
        // `prompt.md` is rendered when the first round starts, once the worktree names the
        // branch it was cut from ([`HostRuns::launch`]).
        if let Err(e) = write_atomic(&dir.join(SECTION_MD), prompt_for.as_bytes())
            .map_err(|e| format!("could not write section.md: {e}"))
            .and_then(|_| write_run(&dir, &rec))
        {
            return Err(Refusal::Internal(e));
        }
        eprintln!(
            "jesse-bridge: hostrun CREATE {run_id} repo={} origin={}{}{}{}",
            rec.repo,
            rec.origin,
            match rec.host {
                RunHost::Studio => "",
                RunHost::Cloud => " host=cloud",
                RunHost::Any => " host=any",
            },
            step.as_ref()
                .map(|(s, i)| format!(" strand={s} item={i}"))
                .unwrap_or_default(),
            match rec.reviewers.as_slice() {
                [] => String::new(),
                ids => format!(" reviewers={} ({})", ids.join(","), picked.source),
            }
        );
        for sk in &rec.reviewers_skipped {
            eprintln!("jesse-bridge: hostrun {run_id}: {}", sk.line());
        }
        for sub in &rec.substituted {
            eprintln!(
                "jesse-bridge: hostrun {run_id}: fallback reviewer {}",
                sub.line()
            );
        }
        // A further run of the item settles the earlier ones still waiting on Jeremy, cut off
        // or failed: the question they asked is now the new run's. Queued, running and paused
        // runs go on, and so does one awaiting merge: its pull request is still owed.
        if req.again {
            if let Some((strand, item_id)) = &step {
                let reason = superseded_reason(&run_id);
                for (d, r) in self.runs() {
                    if r.run_id != run_id
                        && r.step() == Some((strand.as_str(), item_id.as_str()))
                        && settles_without_merge_wait(r.status)
                    {
                        match close_run(&d, &reason, settles_without_merge_wait, now_ms()) {
                            Ok(Some(_)) => self.drop_ready_reviews(&d),
                            Ok(None) => {}
                            Err(e) => {
                                eprintln!("jesse-bridge: hostrun {}: not closed: {e}", r.run_id)
                            }
                        }
                    }
                }
            }
        }
        drop(_gate);
        Ok(StartedRun {
            run_id,
            status: RunStatus::Queued,
            waiting_for: rec.waiting_for.clone(),
        })
    }

    /// The id a further run of `base` would take now (for the "start it too?" question).
    fn next_free_id(&self, base: &str) -> String {
        let dir = self.settings.runs_dir();
        let external = lock(&self.cloud_ids).clone();
        (0..10_000)
            .map(|n| nth_run_id(base, n))
            .find(|id| !dir.join(id).exists() && !external.contains(id))
            .unwrap_or_else(|| base.to_string())
    }

    /// Create and queue a run and start what the queue allows. A strand item's start turn goes
    /// when its first round starts, not here. Every entry point (the route, the tool, a
    /// schedule entry) comes here.
    pub async fn start(self: &Arc<Self>, req: StartRequest) -> Result<StartedRun, Refusal> {
        self.start_on(req, None).await
    }

    /// [`HostRuns::start`] on a host: `cloud` as [`HostRuns::create_on`] takes it. A cloud run
    /// is started by the cloud's own watcher, which the caller wakes.
    pub async fn start_on(
        self: &Arc<Self>,
        req: StartRequest,
        cloud: Option<CloudPart>,
    ) -> Result<StartedRun, Refusal> {
        self.start_as(req, cloud, None).await
    }

    /// [`HostRuns::start_on`], with the agent the start asked for ([`HostRuns::create_as`]).
    pub async fn start_as(
        self: &Arc<Self>,
        req: StartRequest,
        cloud: Option<CloudPart>,
        agent: Option<author::AgentChoice>,
    ) -> Result<StartedRun, Refusal> {
        let this = self.clone();
        let created = tokio::task::spawn_blocking(move || this.create_as(&req, cloud, agent))
            .await
            .map_err(|e| Refusal::Internal(format!("the start task failed: {e}")))??;
        // The start turn waits for the run's first round to start: on the Studio the watcher
        // sends it once the runner has spawned the agent ([`HostRuns::scan`]), on the cloud once
        // its Job runs on a worker ([`HostRuns::cloud_job_running`]).
        let effects = self.pump_blocking().await;
        self.send_effects(effects).await;
        self.wake();
        let rec = self.get(&created.run_id);
        Ok(StartedRun {
            status: rec.as_ref().map(|r| r.status).unwrap_or(created.status),
            waiting_for: rec.and_then(|r| r.waiting_for),
            ..created
        })
    }

    async fn pump_blocking(self: &Arc<Self>) -> Vec<Effect> {
        // Pacing reads the Studio's account first (one request at most, when it is stale and
        // work waits), so the pump below decides on its latest windows.
        let mut effects = self.pace_refresh(PaceAccount::Studio, now_ms()).await;
        let this = self.clone();
        effects.extend(
            tokio::task::spawn_blocking(move || this.pump(now_ms()))
                .await
                .unwrap_or_default(),
        );
        effects
    }

    /// Send one agent turn. Whether the sender accepted it.
    async fn send_turn(&self, text: String) -> bool {
        let Some(turns) = self.sink.get().and_then(|s| s.turns.clone()) else {
            eprintln!("jesse-bridge: hostrun: no turn sender attached; not sent: {text:?}");
            return false;
        };
        match turns.send(text.clone()).await {
            Ok(()) => true,
            Err(e) => {
                eprintln!("jesse-bridge: WARNING: hostrun turn {text:?}: {e}");
                false
            }
        }
    }

    /// Send the start turn [`claim_start_turn`] claimed for `run_id`. One the sender refused, or
    /// that had no sender, is due again, so the next pass that sees the run started tries again.
    async fn send_start_turn(&self, run_id: &str, text: String) {
        if self.send_turn(text).await || !valid_run_id(run_id) {
            return;
        }
        let _ = update_run(&self.settings.run_dir(run_id), |x| {
            if x.start_turn == Some(StartTurn::Sent) {
                x.start_turn = Some(StartTurn::Due);
            }
        });
    }

    async fn send_effects(&self, effects: Vec<Effect>) {
        let notifier = self.sink.get().and_then(|s| s.notifier.clone());
        for e in effects {
            match e {
                Effect::Push {
                    title,
                    body,
                    run_id,
                } => match &notifier {
                    Some(n) => n.notify(title, body, run_id).await,
                    None => eprintln!(
                        "jesse-bridge: hostrun PUSH {run_id}: {title}: {body} (no notifier)"
                    ),
                },
                Effect::StartTurn { run_id, text } => self.send_start_turn(&run_id, text).await,
            }
        }
    }

    /// Whether the disk allows a start: free space at least `min_free_gb`.
    fn disk_ok(&self) -> bool {
        sys::free_bytes(&self.settings.root).is_none_or(|f| f >= self.settings.min_free_bytes)
    }

    /// Start every queued run the caps and the disk allow, in [`queue_order`] (resumed rounds,
    /// then priority, then oldest first), skipping any still blocked; record why each other one
    /// waits.
    pub fn pump(&self, now: u64) -> Vec<Effect> {
        // Short of disk with a run waiting to start: what lies outside the runs is freed first,
        // before the gate is taken ([`HostRuns::relieve_disk`]).
        let mut relief = (!self.disk_ok()
            && self.runs().iter().any(|(_, r)| {
                r.status == RunStatus::Queued && r.host.allows_studio() && !r.on_cloud()
            }))
        .then(|| self.relieve_disk(now));
        let _gate = lock(&self.gate);
        let mut effects = Vec::new();
        // A run a red `main` held goes back to the queue once `main` is green (DJ77).
        let mut runs = self.runs();
        if !self.release_main_red_locked(&runs).is_empty() {
            runs = self.runs();
        }
        // A run on the cloud holds a cloud slot, not one of these.
        let on_studio = |r: &RunRecord| r.status == RunStatus::Running && !r.on_cloud();
        let mut running_total = runs.iter().filter(|(_, r)| on_studio(r)).count();
        let mut per_repo: BTreeMap<String, usize> = BTreeMap::new();
        for (_, r) in runs.iter().filter(|(_, r)| on_studio(r)) {
            *per_repo.entry(r.repo.clone()).or_default() += 1;
        }
        // One queue for both hosts: a Studio slot takes the first that allows the Studio.
        let mut queued: Vec<&(PathBuf, RunRecord)> = runs
            .iter()
            .filter(|(_, r)| {
                r.status == RunStatus::Queued && r.host.allows_studio() && !r.on_cloud()
            })
            .collect();
        // Resumed rounds, then priority, then the order of the wait ([`queue_order`]). Each run
        // is still checked on its own below, so a high run in a full repository leaves the slot
        // to a lower one in an idle repository. Within a priority, a red `main` moves the runs
        // that name its failure (DJ77).
        let ranks = self.queue_ranks(queued.iter().map(|(_, r)| r), now);
        queued.sort_by(|a, b| queue_order_ranked(&a.1, &b.1, &ranks));
        // While any run is paused for the usage limit, nothing new starts: only the paused runs'
        // own rounds, which find out whether the limit has passed.
        let limit_hold = runs.iter().any(|(_, r)| r.status == RunStatus::Paused);
        // While pacing holds the Studio's Claude account, nothing new starts on it either, the
        // reactive hold's probe included, unless Jeremy overrode it for that run.
        let paced = self.pace_hold_now(PaceAccount::Studio, now);
        let mut disk_checked: Option<bool> = None;
        // No overflow agent could take a run this pass ([`HostRuns::pick_round_author`]).
        let mut no_overflow = false;
        for (dir, r) in queued {
            // Held for a red `main` (DJ77): it waits, and says so, until `main` is green.
            if Self::mark_main_red_wait(dir, r) || self.mark_ci_pause_wait(dir, r) {
                continue;
            }
            let probe = r.round().and_then(|x| x.auto.as_deref()) == Some(AUTO_LIMIT);
            // What holds Claude for this run, if anything.
            let claude_hold = if limit_hold && !probe {
                Some("limit")
            } else if paced.is_some() && !r.pace_override {
                Some(WAITING_PACING)
            } else {
                None
            };
            // Only a Claude round waits on Claude ([`author`]): a run asked for Codex or Kimi by
            // name never does, and an `any` run picks its round's author at every round start
            // (DJ57): Claude when Claude is not held, else its current overflow agent while
            // healthy, else the first healthy one, else it waits as a Claude run does.
            let pinned = r.pinned_author();
            let mut round_as: Option<author::Author> = None;
            let held = match pinned {
                Some(author::Author::Claude) => claude_hold,
                Some(_) => None,
                None if claude_hold.is_none() => {
                    round_as = Some(author::Author::Claude);
                    None
                }
                // Overflow is looked for only when the run could take a slot now, and not again
                // in this pass once no agent could take an unconstrained run.
                None => claude_hold.filter(|_| {
                    let room = running_total < self.settings.max_concurrent
                        && per_repo.get(&r.repo).copied().unwrap_or(0)
                            < self.settings.repo_cap(&r.repo);
                    let named = r.source_of_reviewers() == review::SOURCE_EXPLICIT;
                    if room && !(no_overflow && !named) {
                        round_as = self.pick_round_author(r, true);
                        no_overflow |= round_as.is_none() && !named;
                    }
                    round_as.is_none()
                }),
            };
            let waiting = if let Some(h) = held {
                Some(h.to_string())
            } else if running_total >= self.settings.max_concurrent {
                Some("slot".to_string())
            } else if per_repo.get(&r.repo).copied().unwrap_or(0) >= self.settings.repo_cap(&r.repo)
            {
                Some(format!("repo {}", r.repo))
            } else {
                let ok = match disk_checked {
                    Some(ok) => ok,
                    None => {
                        let mut ok = self.disk_ok();
                        if !ok {
                            let total = sys::tree_bytes(&self.settings.root);
                            self.space_pass_locked(now, total, relief.take());
                            ok = self.disk_ok();
                        }
                        disk_checked = Some(ok);
                        ok
                    }
                };
                (!ok).then(|| "disk".to_string())
            };
            match waiting {
                Some(w) => {
                    let push_disk = w == "disk" && !r.disk_pushed;
                    // Pacing's `resume_at` is its reset; any other wait clears the one it set.
                    let pace_until = paced
                        .as_ref()
                        .filter(|_| w == WAITING_PACING)
                        .map(|h| rfc(h.until_ms));
                    let was_paced = r.waiting_for.as_deref() == Some(WAITING_PACING);
                    if r.waiting_for.as_deref() != Some(w.as_str())
                        || push_disk
                        || (pace_until.is_some() && r.resume_at != pace_until)
                    {
                        let _ = update_run(dir, |x| {
                            x.waiting_for = Some(w.clone());
                            if push_disk {
                                x.disk_pushed = true;
                            }
                            if pace_until.is_some() {
                                x.resume_at = pace_until.clone();
                            } else if was_paced {
                                x.resume_at = None;
                            }
                        });
                    }
                    if push_disk {
                        let free = sys::free_bytes(&self.settings.root).unwrap_or(0);
                        let (held, by) = {
                            let h = lock(&self.house);
                            (
                                h.last_total_bytes.unwrap_or(0),
                                h.last_space_pass
                                    .as_ref()
                                    .map(|p| p.freed_by.clone())
                                    .unwrap_or_default(),
                            )
                        };
                        let freed = if by.is_empty() {
                            String::new()
                        } else {
                            format!("; the space pass freed {}", freed_by_text(&by))
                        };
                        effects.push(Effect::Push {
                            title: "Runs waiting for disk".into(),
                            body: format!(
                                "{} is waiting: {} free, the runs hold {}{freed}",
                                r.run_id,
                                human_bytes(free),
                                human_bytes(held)
                            ),
                            run_id: r.run_id.clone(),
                        });
                    }
                }
                None => {
                    if r.pace_override || r.waiting_for.as_deref() == Some(WAITING_PACING) {
                        let _ = update_run(dir, |x| {
                            x.pace_override = false;
                            if x.waiting_for.as_deref() == Some(WAITING_PACING) {
                                x.resume_at = None;
                            }
                        });
                    }
                    // The round's author is recorded before it starts: a Codex or Kimi run's
                    // at its first start, an `any` run's whenever it changes (DJ57), with its
                    // launch material and its own reviewer stood down.
                    let held_text = claude_hold
                        .map(|_| self.claude_held_text(claude_hold, paced.as_ref(), now));
                    let change = round_change(r, pinned, round_as, held_text.as_deref());
                    let fixed;
                    let started: &RunRecord = match &change {
                        Some(c) => {
                            let a = c.author;
                            match self.fix_author(
                                dir,
                                a,
                                c.why.clone(),
                                c.reason.clone(),
                                claude_hold.is_some(),
                            ) {
                                Ok(rec) => fixed = rec,
                                // Not recorded, so not started: launching now would run it on
                                // whatever the old record says. The next pass tries again.
                                Err(e) => {
                                    eprintln!(
                                        "jesse-bridge: hostrun {}: could not record its author \
                                         {}, not started: {e}",
                                        r.run_id,
                                        a.id()
                                    );
                                    continue;
                                }
                            }
                            &fixed
                        }
                        None => r,
                    };
                    // The push says who took it only once the job has started, and only at
                    // the run's first start.
                    if self.launch(dir, started, now) {
                        if let Some(c) = change.filter(|c| c.first) {
                            effects.push(Effect::Push {
                                title: format!("Run started on {}", c.author.label()),
                                body: started_on_body(started, c.why.as_deref()),
                                run_id: started.run_id.clone(),
                            });
                        }
                    }
                    running_total += 1;
                    *per_repo.entry(r.repo.clone()).or_default() += 1;
                }
            }
        }
        effects
    }

    /// Prepare the worktree and start the runner's launchd job for the run's current round. A
    /// failure to prepare finishes the round as failed, with the reason as its report.
    /// Whether the runner's job started.
    fn launch(&self, dir: &Path, rec: &RunRecord, now: u64) -> bool {
        let Some(round) = rec.round().cloned() else {
            return false;
        };
        let worktree = dir.join(WORKTREE_DIR);
        let mut base: Option<git::NewWorktree> = None;
        let prepared: Result<(), String> = (|| {
            if !worktree.exists() {
                if round.n == 1 && rec.base_sha.is_none() {
                    base = Some(git::add_worktree(
                        &self.settings.root,
                        &rec.repo,
                        &self.clone_url(&rec.repo),
                        &worktree,
                        &rec.branch,
                    )?);
                } else {
                    let point = git::restore_worktree(
                        &self.settings.root,
                        &rec.repo,
                        &self.clone_url(&rec.repo),
                        &worktree,
                        &rec.branch,
                        &rec.run_id,
                        &rec.saved_refs,
                    )?;
                    eprintln!(
                        "jesse-bridge: hostrun {}: worktree restored from {} at {}",
                        rec.run_id, point.from, point.sha
                    );
                }
            }
            std::fs::create_dir_all(dir.join(TARGET_DIR))
                .map_err(|e| format!("could not create target/: {e}"))?;
            std::fs::create_dir_all(dir.join(disk::RUN_TMP_DIR))
                .map_err(|e| format!("could not create tmp/: {e}"))?;
            if round.n == 1 && !dir.join(PROMPT_MD).exists() {
                let section = std::fs::read_to_string(dir.join(SECTION_MD))
                    .map_err(|e| format!("could not read section.md: {e}"))?;
                let default_branch = base
                    .as_ref()
                    .map(|b| b.default_branch.clone())
                    .or_else(|| rec.default_branch.clone())
                    .unwrap_or_else(|| "main".to_string());
                let served = served_prompt(
                    &section,
                    &RunPlace {
                        run_id: &rec.run_id,
                        repo: &rec.repo,
                        branch: &rec.branch,
                        default_branch: &default_branch,
                        run_dir: dir,
                        keep_days: self.settings.keep_days,
                        pr_title_tag: self.settings.pr_title_tag(&rec.repo),
                        reviewed: !rec.reviewer_ids().is_empty(),
                        workflow: review::in_workflow(&rec.repo, &self.workflow_repos()),
                        merges: rec.merges,
                    },
                );
                write_atomic(&dir.join(PROMPT_MD), served.as_bytes())
                    .map_err(|e| format!("could not write prompt.md: {e}"))?;
            }
            if round.n > 1 {
                let prev = round.n - 1;
                for (from, to) in [
                    (REPORT_MD.to_string(), format!("report-r{prev}.md")),
                    (EXIT_JSON.to_string(), format!("exit-r{prev}.json")),
                ] {
                    if dir.join(&from).exists() {
                        std::fs::rename(dir.join(&from), dir.join(&to))
                            .map_err(|e| format!("could not set {from} aside: {e}"))?;
                    }
                }
            }
            Ok(())
        })();
        let offset = std::fs::metadata(dir.join(STREAM))
            .map(|m| m.len())
            .unwrap_or(0);
        let started = rfc(now);
        let base_fields = base.clone();
        let label_for_record = self.settings.label(&rec.run_id);
        let draft_env = self.draft_agent_env(rec);
        // What the round is told of a red `main` (DJ77), fixed as it starts.
        let main_note = self.main_red_note(&rec.repo, now);
        let _ = update_run(dir, |r| {
            settle_start_turn(r);
            // The draft's own build and temp folders, unless the record already names them.
            for (k, v) in &draft_env {
                r.agent_env.entry(k.clone()).or_insert_with(|| v.clone());
            }
            r.status = RunStatus::Running;
            r.waiting_for = None;
            r.disk_pushed = false;
            r.stalled_since = None;
            r.pgid = None;
            r.finished_at = None;
            r.error = None;
            r.started_at.get_or_insert_with(|| started.clone());
            r.label = Some(label_for_record.clone());
            r.last_event_at = Some(started.clone());
            if let Some(b) = &base_fields {
                r.base_sha = Some(b.base_sha.clone());
                r.default_branch = Some(b.default_branch.clone());
            }
            let author = r.author();
            if let Some(cur) = r.round_mut() {
                cur.started_at = Some(started.clone());
                cur.stream_offset = offset;
                cur.author = Some(author);
                cur.main_red_note = main_note.clone();
            }
            r.cleanup.kept = true;
        });
        // Every message still waiting for the hook is in the mailbox, whatever wrote the record
        // (a run the cloud gave back to the Studio carries its messages here).
        for m in rec
            .messages
            .iter()
            .filter(|m| m.waiting() && m.channel == mailbox::CHANNEL_TOOL_CALL)
        {
            let _ =
                mailbox::write_message(&dir.join(mailbox::MAILBOX_DIR), &m.file_name(), &m.mail());
        }
        let label = self.settings.label(&rec.run_id);
        let outcome = prepared.and_then(|_| {
            let runner = self.settings.runner_path().ok_or_else(|| {
                format!("the runner {} is missing", self.settings.runner.display())
            })?;
            let mut env: Vec<(String, String)> = ENV_ALLOWLIST
                .iter()
                .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
                .collect();
            // Where the runner finds the attribution hooks and settings. The runner's own,
            // not the agent's: it is not on the allowlist the agent's environment is cut to.
            if let Some(a) = &self.settings.attribution_dir {
                env.push((
                    runner::ATTRIBUTION_ENV.to_string(),
                    a.to_string_lossy().into_owned(),
                ));
            }
            // A Codex or Kimi author's launch material, and Kimi's key for this round: in the
            // job's environment only, for the runner to hand the agent.
            let secret = self.author_secret(rec)?;
            let plist = sys::render_plist(&label, &runner, dir, &dir.join(RUNNER_LOG), &env);
            let Some(token) = secret else {
                write_atomic(&dir.join(JOB_PLIST), plist.as_bytes())
                    .map_err(|e| format!("could not write job.plist: {e}"))?;
                let _ = self.launcher.bootout(&label);
                return self.launcher.bootstrap(&dir.join(JOB_PLIST), &label);
            };
            let mut with_key = env.clone();
            with_key.push((author::AUTHOR_TOKEN_ENV.to_string(), token));
            let keyed = sys::render_plist(&label, &runner, dir, &dir.join(RUNNER_LOG), &with_key);
            write_atomic(&dir.join(JOB_PLIST), keyed.as_bytes())
                .map_err(|e| format!("could not write job.plist: {e}"))?;
            let _ = self.launcher.bootout(&label);
            let booted = self.launcher.bootstrap(&dir.join(JOB_PLIST), &label);
            // launchd has read it: the file on disk keeps no key. A file that cannot be
            // rewritten is removed instead (launchd keeps the job it loaded).
            if write_atomic(&dir.join(JOB_PLIST), plist.as_bytes()).is_err() {
                let _ = std::fs::remove_file(dir.join(JOB_PLIST));
            }
            booted
        });
        match outcome {
            Ok(()) => {
                // The messages this round carries in its text reach the agent now that its
                // runner has started, and not before.
                if rec
                    .messages
                    .iter()
                    .any(|m| m.carried_to_round == Some(round.n))
                {
                    let _ = update_run(dir, |r| delivered_with_round(r, round.n, &started));
                }
                eprintln!(
                    "jesse-bridge: hostrun START {} round {} label {label}",
                    rec.run_id, round.n
                );
                true
            }
            Err(e) => {
                // No agent ran this round's text: what it carried waits for the next round.
                let _ = update_run(dir, |r| {
                    for m in r.messages.iter_mut() {
                        if m.carried_to_round == Some(round.n) && m.delivered_at.is_none() {
                            m.carried_to_round = None;
                        }
                    }
                });
                eprintln!("jesse-bridge: hostrun {}: could not start: {e}", rec.run_id);
                let _ = std::fs::write(
                    dir.join(REPORT_MD),
                    format!("The run could not start: {e}\n"),
                );
                let _ = write_exit(
                    dir,
                    &ExitInfo {
                        round: round.n,
                        code: Some(-1),
                        signal: None,
                        ended_at: rfc(now),
                    },
                );
                let _ = update_run(dir, |r| r.error = Some(e.clone()));
                false
            }
        }
    }

    /// Who authors the next round of the `any` run `r` on the Studio ([`author::round_author`]):
    /// Claude unless `claude_held`, else its current author or the first of `[devjob]
    /// overflow_agents` that can author it now: healthy by the reviewer's own check of its
    /// registry entry, its launch material at hand, and not one of the reviewers the run named
    /// (an author never reviews its own run). `None` while Claude is held with no author agents
    /// attached or none healthy.
    fn pick_round_author(&self, r: &RunRecord, claude_held: bool) -> Option<author::Author> {
        let kits = self.authors.get();
        let named = self.named_authors(r);
        let agents = lock(&self.overflow_agents).clone();
        author::round_author(claude_held, r.author, &agents, |a| {
            kits.is_some_and(|k| {
                !named.contains(&a)
                    && a.registry_id()
                        .is_some_and(|id| self.check_reviewer(id).is_ok())
                    && k.kit(a).is_ok()
            })
        })
    }

    /// The authors among the reviewers `r` named itself: no overflow may take it as its author.
    fn named_authors(&self, r: &RunRecord) -> Vec<author::Author> {
        if r.source_of_reviewers() == review::SOURCE_EXPLICIT {
            r.reviewer_ids()
                .iter()
                .filter_map(|id| self.reviewer_author(id))
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Who authors the next round of the cloud `any` run `r` while Claude is held in the cloud
    /// ([`author::round_author`], DJ57): its current author, else the first of `[devjob.cloud]
    /// overflow_agents`, that can author it at `now` (DJ45): not out of use for a failed cloud
    /// credential, and not one of the reviewers the run named. The cloud's agents run on the cluster's credentials, so the Studio's health
    /// checks of its own Codex and Kimi do not apply. `None` with no author agents attached,
    /// as on the Studio.
    fn pick_cloud_round_author(
        &self,
        r: &RunRecord,
        runs: &[(PathBuf, RunRecord)],
        now: u64,
        pool: &str,
    ) -> Option<author::Author> {
        self.authors.get()?;
        let named = self.named_authors(r);
        let (agents, retry_ms) = {
            let c = lock(&self.cloud_overflow);
            (c.agents.clone(), c.retry_ms)
        };
        author::round_author(true, r.author, &agents, |a| {
            !named.contains(&a)
                && cloud_down_until(runs, a, retry_ms, pool).is_none_or(|until| until <= now)
        })
    }

    /// What a cloud Job of author `a` is started with: the image's program and the model the
    /// Studio's author resolution names ([`author::Authors::model`]). Never a key: the cloud's
    /// credentials are the cluster Secret's.
    fn cloud_launch(&self, a: author::Author) -> author::AuthorLaunch {
        author::AuthorLaunch {
            program: author::cloud_program(a).to_string(),
            model: self.authors.get().and_then(|k| k.model(a)),
            ..author::AuthorLaunch::default()
        }
    }

    /// [`HostRuns::check_reviewer`] for a review of a run authored by `a`: a reviewer that is the
    /// author itself is refused, since an author never reviews its own run. Claude's runs are
    /// reviewed as they always were.
    fn check_reviewer_of(&self, a: author::Author, id: &str) -> Result<ReviewerInfo, String> {
        let info = self.check_reviewer(id)?;
        if a != author::Author::Claude
            && author::author_of_reviewer(&info.id, &info.harness) == Some(a)
        {
            return Err(format!(
                "reviewer {:?} is {}, the run's own author: an author never reviews its own run",
                info.id,
                a.label()
            ));
        }
        Ok(info)
    }

    /// Why `rec`'s author may not have `id` review its run: it is that author's own model (a
    /// reviewer kept when no other could stand in, [`HostRuns::fix_author_with`]). `None` for
    /// a Claude run, which is reviewed as it always was.
    fn author_conflict(&self, rec: &RunRecord, id: &str) -> Option<String> {
        let a = rec.author();
        (a != author::Author::Claude && self.reviewer_author(id) == Some(a)).then(|| {
            format!(
                "reviewer {id:?} is {}, the run's own author: an author never reviews its own run",
                a.label()
            )
        })
    }

    /// Which author the reviewer `id` is ([`author::author_of_reviewer`]); by its id alone when
    /// the registry cannot say now.
    fn reviewer_author(&self, id: &str) -> Option<author::Author> {
        match self.check_reviewer(id) {
            Ok(i) => author::author_of_reviewer(&i.id, &i.harness),
            Err(_) => [
                author::Author::Codex,
                author::Author::Kimi,
                author::Author::Antigravity,
            ]
            .into_iter()
            .find(|a| a.registry_id() == Some(id.trim())),
        }
    }

    /// Why Claude held a run that overflowed, for its record and its push.
    fn claude_held_text(&self, hold: Option<&str>, paced: Option<&PaceHold>, now: u64) -> String {
        match (hold, paced) {
            (Some(WAITING_PACING), Some(h)) => format!(
                "Claude is paced ({} at {:.0}%) until {}",
                h.window,
                h.used_percent,
                local_clock(h.until_ms, now)
            ),
            _ => "Claude is paused for the usage limit".to_string(),
        }
    }

    /// Fix `a` as the author of the run in `dir` for the round about to start: at its first
    /// start, or at a later round of an `any` run whose author changes (DJ57). Its launch
    /// material, why it overflowed, why the round's author changed (`reason`), and a reviewer
    /// that is the author replaced ([`HostRuns::stand_down_author`]). The record as written.
    /// Launch material that cannot be had is left absent, and the round fails saying why.
    fn fix_author(
        &self,
        dir: &Path,
        a: author::Author,
        why: Option<String>,
        reason: Option<String>,
        claude_held: bool,
    ) -> Result<RunRecord, String> {
        let kit = (a != author::Author::Claude)
            .then(|| self.authors.get().map(|k| k.kit(a)))
            .flatten();
        let launch = match kit {
            Some(Ok(kit)) => Some(kit.launch),
            Some(Err(e)) => {
                eprintln!(
                    "jesse-bridge: hostrun {}: no launch material: {e}",
                    a.label()
                );
                None
            }
            None => None,
        };
        self.fix_author_with(dir, a, launch, why, reason, claude_held)
    }

    /// [`HostRuns::fix_author`] with the launch material given: the Studio's from its kit, a
    /// cloud run's from [`HostRuns::cloud_launch`]. A new author starts a session of its own:
    /// the earlier author's session or thread is forgotten, and the worktree, the branch and
    /// its saved work carry the run across.
    fn fix_author_with(
        &self,
        dir: &Path,
        a: author::Author,
        launch: Option<author::AuthorLaunch>,
        why: Option<String>,
        reason: Option<String>,
        claude_held: bool,
    ) -> Result<RunRecord, String> {
        let subs = self.stand_down_author(&read_run(dir)?, a, claude_held);
        let rec = update_run(dir, |r| {
            if r.author() != a {
                r.session_id = None;
                r.desk_command = None;
            }
            r.author = (a != author::Author::Claude).then_some(a);
            r.author_launch = launch.clone();
            r.overflow = why.clone();
            if let Some(cur) = r.round_mut() {
                cur.author = Some(a);
                cur.author_reason = reason.clone();
            }
            apply_stand_down(r, &subs);
        })?;
        eprintln!(
            "jesse-bridge: hostrun {} round {} AUTHOR {}{}",
            rec.run_id,
            rec.rounds.len(),
            a.id(),
            reason
                .as_deref()
                .or(why.as_deref())
                .map(|w| format!(" ({w})"))
                .unwrap_or_default()
        );
        Ok(rec)
    }

    /// Whether Claude is held on the Studio now: a run paused for the usage limit, or pacing.
    /// What a reviewer standing in for an author is picked against ([`HostRuns::stand_down_author`]).
    fn studio_claude_held(&self, now: u64) -> bool {
        studio_paused_in(&self.runs()) || self.pace_hold_now(PaceAccount::Studio, now).is_some()
    }

    /// The reviewers for the review the head of `rec`'s last round is about to get, picked now
    /// against the author of that round (DJ57), in [`author::Author::stand_in_reviewers`]
    /// order: each reviewer stands for the one the run asked for ([`asked_reviewer`]), before
    /// any author stood it down. One asked for that is the head's author is replaced by the
    /// first stand-in that can review now; one asked for that is not is put back where an
    /// earlier author had it stood down. `claude_held` is asked only when a stand-in is picked.
    /// Applied to the record with [`apply_stand_down`] where the review cycle opens.
    #[allow(clippy::type_complexity)]
    fn stand_down_for_head(
        &self,
        rec: &RunRecord,
        claude_held: impl FnOnce() -> bool,
    ) -> Vec<(Result<review::Substitution, review::Skipped>, String)> {
        let a = rec
            .round()
            .and_then(|r| r.author)
            .unwrap_or_else(|| rec.author());
        let ids = rec.reviewer_ids();
        let asked: Vec<String> = ids.iter().map(|id| asked_reviewer(rec, id)).collect();
        let is_author =
            |id: &str| a != author::Author::Claude && self.reviewer_author(id) == Some(a);
        if asked == ids && !asked.iter().any(|id| is_author(id)) {
            return Vec::new();
        }
        let mut held = None;
        let mut claude_held = Some(claude_held);
        let mut on = ids.clone();
        let mut out = Vec::new();
        for (cur, orig) in ids.iter().zip(&asked) {
            if is_author(orig) {
                let h = *held.get_or_insert_with(|| claude_held.take().is_some_and(|f| f()));
                let stand_in = a.stand_in_reviewers(h).into_iter().find_map(|c| {
                    if c != cur && on.iter().any(|x| x == c) {
                        return None;
                    }
                    let info = self.check_reviewer(c).ok()?;
                    (author::author_of_reviewer(&info.id, &info.harness) != Some(a)).then_some(info)
                });
                let reason = format!(
                    "{} authors the run, and {}",
                    a.label(),
                    review::AUTHOR_STAND_DOWN
                );
                match stand_in {
                    Some(info) if &info.id == cur => {}
                    Some(info) => {
                        on.retain(|x| x != cur);
                        on.push(info.id.clone());
                        out.push((
                            Ok(review::Substitution {
                                from: cur.clone(),
                                to: info.id.clone(),
                                reason,
                                retry: false,
                            }),
                            info.label,
                        ));
                    }
                    // Nobody to stand in: a reviewer that is not the author stays.
                    None if !is_author(cur) => {}
                    None => out.push((
                        Err(review::Skipped {
                            reviewer: cur.clone(),
                            reason: format!("{reason}, and no other reviewer could stand in"),
                        }),
                        String::new(),
                    )),
                }
            } else if cur != orig && !on.iter().any(|x| x == orig) {
                // Stood down for an earlier round's author: the reviewer asked for reviews this
                // head, when it can.
                let Ok(info) = self.check_reviewer(orig) else {
                    continue;
                };
                on.retain(|x| x != cur);
                on.push(info.id.clone());
                out.push((
                    Ok(review::Substitution {
                        from: cur.clone(),
                        to: info.id.clone(),
                        reason: format!(
                            "{} wrote the head under review, so the reviewer asked for reviews it",
                            a.label()
                        ),
                        retry: false,
                    }),
                    info.label,
                ));
            }
        }
        out
    }

    /// Each of `r`'s reviewers that is the author `a`, and who reviews in its place: the first
    /// of [`author::Author::stand_in_reviewers`] that can review and is not on the run already
    /// (with its label), else nobody (`Err`, the reviewer skipped).
    #[allow(clippy::type_complexity)]
    fn stand_down_author(
        &self,
        r: &RunRecord,
        a: author::Author,
        claude_held: bool,
    ) -> Vec<(Result<review::Substitution, review::Skipped>, String)> {
        let mut on: Vec<String> = r.reviewer_ids();
        let mut out = Vec::new();
        for id in r.reviewer_ids() {
            if self.reviewer_author(&id) != Some(a) {
                continue;
            }
            let reason = format!(
                "{} authors the run, and {}",
                a.label(),
                review::AUTHOR_STAND_DOWN
            );
            let stand_in = a.stand_in_reviewers(claude_held).into_iter().find_map(|c| {
                if on.iter().any(|x| x == c) {
                    return None;
                }
                let info = self.check_reviewer(c).ok()?;
                (author::author_of_reviewer(&info.id, &info.harness) != Some(a)).then_some(info)
            });
            match stand_in {
                Some(info) => {
                    on.push(info.id.clone());
                    out.push((
                        Ok(review::Substitution {
                            from: id.clone(),
                            to: info.id.clone(),
                            reason,
                            retry: false,
                        }),
                        info.label,
                    ));
                }
                None => out.push((
                    Err(review::Skipped {
                        reviewer: id.clone(),
                        reason: format!("{reason}, and no other reviewer could stand in"),
                    }),
                    String::new(),
                )),
            }
        }
        out
    }

    /// What a round of `rec`'s author needs from the bridge beyond its record: nothing for
    /// Claude and Codex (Codex logs in from its own home), the key for Kimi and Antigravity. `Err`
    /// when a run of another agent has no launch material, or its key cannot be had now.
    fn author_secret(&self, rec: &RunRecord) -> Result<Option<String>, String> {
        let a = rec.author();
        if a == author::Author::Claude {
            return Ok(None);
        }
        if rec.author_launch.is_none() {
            return Err(format!(
                "{} cannot author runs on this bridge: it has no launch material",
                a.label()
            ));
        }
        if a == author::Author::Codex {
            return Ok(None);
        }
        let kits = self
            .authors
            .get()
            .ok_or_else(|| "this bridge has no author agents attached".to_string())?;
        kits.kit(a)?
            .token
            .map(Some)
            .ok_or_else(|| format!("{} has no key on this bridge", a.label()))
    }

    /// The [`disk::CARGO_TARGET_DIR_ENV`] and [`disk::TMPDIR_ENV`] the run's draft names in its
    /// front matter, each an absolute path; nothing for a run with no draft or a draft that names
    /// neither.
    fn draft_agent_env(&self, rec: &RunRecord) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let Some(src) = rec
            .prompt_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(self.notes_root.join(p)).ok())
        else {
            return out;
        };
        for k in [disk::CARGO_TARGET_DIR_ENV, disk::TMPDIR_ENV] {
            if let Some(v) = fm(&src, k).map(|v| unquote(strip_comment(&v))) {
                if Path::new(&v).is_absolute() {
                    out.insert(k.to_string(), v);
                } else if !v.is_empty() {
                    eprintln!(
                        "jesse-bridge: hostrun {}: the draft's {k} {v:?} is not an absolute path; \
                         ignored",
                        rec.run_id
                    );
                }
            }
        }
        out
    }

    /// A new round on a finished run: the same worktree and session, the reply on stdin. A
    /// cloud run's next round is its next Job, on the same branch and pull request, with the
    /// reply after its prompt ([`crate::devjob::cloud::record_job`]).
    pub fn reply(&self, run_id: &str, text: &str) -> Result<RunRecord, Refusal> {
        self.reply_to(run_id, text).map(|o| o.record)
    }

    /// A cloud run `needs_you` because its capped chain stopped on its open pull request
    /// (DJ67): its last round's report leads with
    /// [`crate::devjob::capped_needs_reply_line`], and a plain continue goes on with it.
    fn capped_waits_on_reply(&self, r: &RunRecord) -> bool {
        r.on_cloud()
            && r.round()
                .and_then(|x| x.report_path.as_deref())
                .and_then(|p| std::fs::read_to_string(self.notes_root.join(p)).ok())
                .is_some_and(|t| crate::devjob::reported_needs_reply(&t).is_some())
    }

    /// [`HostRuns::reply`], saying what it did. On a `running` run the text is not a round: it
    /// is queued as a message ([`mailbox`]) the agent reads after its current tool call, or,
    /// when its agent takes no added context, at the head of its next round. A run whose start
    /// review has not been handed off yet never gets a round of its own: the reply is held in
    /// `pending_reply` and goes first in the findings' round (at once when they are ready; a
    /// review that could not run is run again). Every other status keeps the reply's own
    /// behavior.
    pub fn reply_to(&self, run_id: &str, text: &str) -> Result<ReplyOutcome, Refusal> {
        if text.trim().is_empty() {
            return Err(Refusal::Invalid("the reply is empty".into()));
        }
        if text.len() > devjob::MAX_PROMPT_BYTES {
            return Err(Refusal::Invalid(format!(
                "the reply is {} bytes; the most is {}",
                text.len(),
                devjob::MAX_PROMPT_BYTES
            )));
        }
        let _gate = lock(&self.gate);
        if text.trim() == CONTINUE_TEXT {
            match self.get(run_id) {
                // A capped cloud chain on a pull request that stopped (DJ67) asked nothing: a
                // continue is the answer its report asks for.
                Some(r) if r.status == RunStatus::NeedsYou && !self.capped_waits_on_reply(&r) => {
                    return Err(Refusal::State(format!(
                        "{run_id} asked a question and needs an answer: an empty \
                         \"{CONTINUE_TEXT}\" would answer it blind. Reply with the answer."
                    )));
                }
                // The run is waiting for a merge: a blind continue would carry on as if it
                // had happened. Merging resumes it; a reply says what to do instead.
                Some(r) if r.status == RunStatus::AwaitingMerge => {
                    let url = r.merge_wait.map(|w| w.url).unwrap_or_default();
                    return Err(Refusal::State(format!(
                        "{run_id} is waiting for the merge of {url}: an empty \
                         \"{CONTINUE_TEXT}\" would carry on as if it had merged. Merge it and \
                         the run resumes by itself, or reply with what to do instead."
                    )));
                }
                _ => {}
            }
        }
        if let Some(rec) = self.get(run_id).filter(|r| r.status == RunStatus::Running) {
            let msg = self.new_message(&rec, text, false, now_ms());
            if let Some(out) = self.queue_message_locked(&rec, &msg)? {
                return Ok(out);
            }
        }
        // A REVIEWED run whose start review has not been handed off: nothing runs the agent
        // without it. Findings that landed go in one round with the reply; a review still
        // running holds the reply; one that could not run runs again, holding the reply.
        if let Some(rec) = self.get(run_id) {
            if let Some(out) = self.reply_before_review_locked(&rec, text)? {
                return Ok(out);
            }
        }
        // Held by pacing: Jeremy overrides it. The run starts at the next pump under the usual
        // slot, repository and cost rules; its round is the one queued, so the reply adds none.
        if self.get(run_id).is_some_and(|r| {
            r.status == RunStatus::Queued && r.waiting_for.as_deref() == Some(WAITING_PACING)
        }) {
            let record = update_run(&self.settings.run_dir(run_id), |x| {
                if x.status == RunStatus::Queued {
                    x.pace_override = true;
                }
            })
            .map_err(Refusal::Internal)?;
            eprintln!("jesse-bridge: hostrun {run_id}: pacing overridden by a reply");
            return Ok(ReplyOutcome {
                record,
                message: None,
                cloud_error: None,
                held_for_review: false,
            });
        }
        // Held for the cloud's usage limit: Jeremy raised it. The run starts now as the hold's
        // probe; its round is the one the limit held, as it was, so the reply adds none.
        if self
            .get(run_id)
            .is_some_and(|r| r.status == RunStatus::Queued && r.cloud_limit().is_some())
        {
            let now = rfc(now_ms());
            let record = update_run(&self.settings.run_dir(run_id), |x| {
                if x.status == RunStatus::Queued {
                    if let Some(l) = x.cloud.as_mut().and_then(|c| c.limit.as_mut()) {
                        l.released = true;
                        x.resume_at = Some(now.clone());
                    }
                }
            })
            .map_err(Refusal::Internal)?;
            eprintln!(
                "jesse-bridge: hostrun {run_id}: released from the cloud's usage limit hold by a \
                 reply"
            );
            return Ok(ReplyOutcome {
                record,
                message: None,
                cloud_error: None,
                held_for_review: false,
            });
        }
        self.queue_round_locked(run_id, text, None)
            .map(|record| ReplyOutcome {
                record,
                message: None,
                cloud_error: None,
                held_for_review: false,
            })
    }

    /// A reply to a reviewed run whose start review has not been handed off
    /// ([`RunRecord::open_start_cycle`]). The caller holds the gate. With findings ready, one
    /// round carries the reply and then the findings. With the review still running, the reply
    /// is held on the record and the run is `reviewing`: no round, until the review lands. With
    /// no review that ran (it could not run, or was dropped), the review runs again from the
    /// start, the run's own reviewers first, and the reply is held for it. `None` for every
    /// other run, which a reply continues as before.
    fn reply_before_review_locked(
        &self,
        rec: &RunRecord,
        text: &str,
    ) -> Result<Option<ReplyOutcome>, Refusal> {
        let Some(cycle) = rec.open_start_cycle() else {
            return Ok(None);
        };
        let members: Vec<&Review> = rec
            .reviews
            .iter()
            .filter(|v| v.cycle_of() == cycle)
            .collect();
        let running = members.iter().any(|v| v.status == ReviewStatus::Running);
        let ready = members.iter().any(|v| v.status == ReviewStatus::Ready);
        if !running && ready {
            let record = self.hand_off_locked(&rec.run_id, cycle, Some(text))?;
            return Ok(Some(ReplyOutcome {
                record,
                message: None,
                cloud_error: None,
                held_for_review: false,
            }));
        }
        let again = !running;
        let now = rfc(now_ms());
        let record = update_run(&self.settings.run_dir(&rec.run_id), |r| {
            r.clear_answered();
            r.pending_reply = Some(match r.pending_reply.take() {
                Some(p) => format!("{}\n\n{text}", p.trim_end()),
                None => text.to_string(),
            });
            if again {
                r.push_start_cycle(&now);
            }
            r.status = RunStatus::Reviewing;
            r.closed_reason = None;
            r.closed_at = None;
        })
        .map_err(Refusal::Internal)?;
        eprintln!(
            "jesse-bridge: hostrun {}: reply held for its review{}",
            rec.run_id,
            if again { ", which runs again" } else { "" }
        );
        self.wake();
        Ok(Some(ReplyOutcome {
            record,
            message: None,
            cloud_error: None,
            held_for_review: true,
        }))
    }

    /// Whether the agent running `rec` reads a message after its current tool call: a Studio
    /// run's Claude Code always does, and on the cloud Claude Code and Codex do (both add a
    /// `PostToolUse` hook's `additionalContext` to the next turn) while Gemini is not known to.
    /// A cloud run this bridge cannot reach the cloud for gets its messages next round.
    pub fn takes_messages(&self, rec: &RunRecord) -> bool {
        if !rec.is_cloud() {
            // The runner wires the hook only when `jesse-hook` sits beside it, and only into
            // Claude Code: a Codex or Antigravity author's messages wait for its next round.
            return matches!(rec.author(), author::Author::Claude | author::Author::Kimi)
                && self.settings.steer_hook().is_some();
        }
        let Some(cloud) = self.cloud_jobs.get() else {
            return false;
        };
        // The run's own agent, as its Job runs it: Claude, Codex and Kimi (Claude Code) read
        // the mailbox, Gemini does not. A record from before 0.239.0 that names no agent runs
        // the cloud's default.
        if rec.cloud_gemini() {
            return false;
        }
        if rec.agent_choice().is_some() || rec.author.is_some() {
            return true;
        }
        let agent = rec
            .cloud
            .as_ref()
            .and_then(|c| c.agent.as_deref())
            .and_then(|a| devjob::Agent::parse(a).ok())
            .unwrap_or_else(|| cloud.default_agent());
        matches!(agent, devjob::Agent::Claude | devjob::Agent::Codex)
    }

    /// A message `text` to the running run `rec`, sent at `now`, on no record yet. `merge_base`
    /// marks the bridge's own message to merge the base ([`RunMessage::merge_base`]).
    fn new_message(&self, rec: &RunRecord, text: &str, merge_base: bool, now: u64) -> RunMessage {
        // Strictly after the run's last message, so the mailbox's name order (time, then id) is
        // always the order they were sent, even two in one millisecond.
        let last = rec
            .messages
            .iter()
            .filter_map(|m| ms_of(&m.queued_at))
            .max();
        let now = last.map_or(now, |l| now.max(l + 1));
        let channel = if self.takes_messages(rec) {
            mailbox::CHANNEL_TOOL_CALL
        } else {
            mailbox::CHANNEL_NEXT_ROUND
        };
        RunMessage {
            id: mailbox::new_id(),
            text: text.to_string(),
            queued_at: rfc(now),
            delivered_at: None,
            channel: channel.to_string(),
            round: rec.round().map(|r| r.n).unwrap_or(1),
            carried_to_round: None,
            merge_base,
        }
    }

    /// Queue `msg` ([`HostRuns::new_message`]) to the running run `rec`. The caller holds the
    /// gate. `None` when the run stopped running meanwhile: the caller queues a round instead.
    fn queue_message_locked(
        &self,
        rec: &RunRecord,
        msg: &RunMessage,
    ) -> Result<Option<ReplyOutcome>, Refusal> {
        let dir = self.settings.run_dir(&rec.run_id);
        let channel = msg.channel.as_str();
        // On the Studio the file goes first, so a message on the record is always in the
        // mailbox. The cloud's ConfigMap is patched once the record has it
        // ([`HostRuns::reply_full_and_pump`]).
        let file = (!rec.on_cloud() && channel == mailbox::CHANNEL_TOOL_CALL)
            .then(|| dir.join(mailbox::MAILBOX_DIR).join(msg.file_name()));
        if let Some(f) = &file {
            mailbox::write_message(
                &dir.join(mailbox::MAILBOX_DIR),
                &msg.file_name(),
                &msg.mail(),
            )
            .map_err(|e| Refusal::Internal(format!("could not write {}: {e}", f.display())))?;
        }
        let mut queued = false;
        let record = update_run(&dir, |r| {
            if r.status == RunStatus::Running {
                r.messages.push(msg.clone());
                queued = true;
            }
        })
        .map_err(Refusal::Internal)?;
        if !queued {
            if let Some(f) = &file {
                let _ = std::fs::remove_file(f);
            }
            return Ok(None);
        }
        eprintln!(
            "jesse-bridge: hostrun MESSAGE {} {} ({channel})",
            rec.run_id, msg.id
        );
        Ok(Some(ReplyOutcome {
            record,
            message: Some(msg.clone()),
            cloud_error: None,
            held_for_review: false,
        }))
    }

    /// Read the Studio hook's delivery markers into the record's `delivered_at`. Only a Studio
    /// run with a message still waiting is read; any other is answered as it is.
    pub fn sync_messages(&self, run_id: &str) -> Option<RunRecord> {
        let rec = self.get(run_id)?;
        if rec.on_cloud() || !rec.messages.iter().any(RunMessage::waiting) {
            return Some(rec);
        }
        let dir = self.settings.run_dir(run_id);
        let marks = mailbox::delivered_marks(&dir.join(mailbox::MAILBOX_DIR));
        if marks.is_empty() {
            return Some(rec);
        }
        update_run(&dir, |r| apply_marks(r, &marks)).ok()
    }

    /// What the cloud's log said was delivered ([`mailbox::parse_delivered_lines`]), into the
    /// record that owns the Job `job`. Answers the record, `None` when no run owns the Job.
    pub fn cloud_messages_delivered(
        &self,
        job: &str,
        delivered: &BTreeMap<String, Option<String>>,
    ) -> Option<RunRecord> {
        let (dir, rec) = self.runs().into_iter().find(|(_, r)| r.owns_job(job))?;
        let now = rfc(now_ms());
        let any = rec
            .messages
            .iter()
            .any(|m| m.waiting() && delivered.contains_key(&m.id));
        if !any {
            return Some(rec);
        }
        let marks: BTreeMap<String, String> = delivered
            .iter()
            .map(|(id, at)| (id.clone(), at.clone().unwrap_or_else(|| now.clone())))
            .collect();
        update_run(&dir, |r| apply_marks(r, &marks)).ok()
    }

    /// The run that owns the Job `job`, if any.
    pub fn record_of_job(&self, job: &str) -> Option<RunRecord> {
        self.runs()
            .into_iter()
            .map(|(_, r)| r)
            .find(|r| r.owns_job(job))
    }

    /// Queue a new round on a finished or paused run. The caller holds the gate. `auto` names
    /// the watcher's own rounds ([`AUTO_LIMIT`], [`AUTO_RESTART`]); a person's reply is `None`.
    fn queue_round_locked(
        &self,
        run_id: &str,
        text: &str,
        auto: Option<&str>,
    ) -> Result<RunRecord, Refusal> {
        self.queue_round_with(run_id, text, auto, |_, _| {})
    }

    /// [`HostRuns::queue_round_locked`], with `also` applied to the record in the same write,
    /// given the new round's number. Only the review's own hand off ([`AUTO_REVIEW`]) may queue
    /// a round on a `reviewing` run. A Studio round of a run whose start review is not yet
    /// handed off is served [`review::REVIEWED_RUN_SENTENCE`] (or its local form) once, so it
    /// opens no pull request for merging; a cloud one runs as `continue-hold` instead.
    fn queue_round_with(
        &self,
        run_id: &str,
        text: &str,
        auto: Option<&str>,
        also: impl FnOnce(&mut RunRecord, u32),
    ) -> Result<RunRecord, Refusal> {
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))?;
        let handing_off = auto == Some(AUTO_REVIEW) && rec.status == RunStatus::Reviewing;
        if !handing_off
            && !matches!(
                rec.status,
                RunStatus::NeedsYou
                    | RunStatus::AwaitingMerge
                    | RunStatus::Reported
                    | RunStatus::Failed
                    | RunStatus::Interrupted
                    | RunStatus::Paused
                    | RunStatus::Closed
            )
        {
            if rec.status == RunStatus::Reviewing {
                return Err(Refusal::State(format!(
                    "{run_id} is being reviewed; its next round is the review's hand off"
                )));
            }
            return Err(Refusal::State(format!(
                "{run_id} is {}; a reply needs it to be needs_you, reported, failed, interrupted, \
                 paused or closed",
                rec.status.label()
            )));
        }
        let restored_note = self.prepare_round(&rec)?;
        self.queue_round_prepared(&rec, text, auto, restored_note, also)
    }

    /// What a new round of `rec` needs on disk before it is queued: a cloud run's branch on
    /// origin (asked of origin), or a Studio run's removed worktree restored from its branch or
    /// its saved work ([`git::restore_point`]). Returns the note the agent is told when it
    /// continues from saved work. It may read origin, so the land sweep calls it before it
    /// takes the gate ([`HostRuns::queue_round_prepared`]).
    fn prepare_round(&self, rec: &RunRecord) -> Result<Option<String>, Refusal> {
        let run_id = rec.run_id.as_str();
        let dir = self.settings.run_dir(run_id);
        if rec.on_cloud() {
            // A cloud run's work is its pushed branch; the bridge may never have cloned the
            // repository to ask origin about it.
            let (root, url) = (self.settings.root.clone(), self.clone_url(&rec.repo));
            let _ = git::lock_repo(&root, &rec.repo)
                .and_then(|_l| git::ensure_bare(&git::bare_path(&root, &rec.repo), &url));
        }
        // A Studio run whose worktree is gone continues from its branch or from its saved work
        // ([`git::restore_point`]); the agent is told when it is the saved work.
        let mut restored_note: Option<String> = None;
        if !dir.join(WORKTREE_DIR).exists() {
            if rec.on_cloud() {
                // A held round (`continue-hold`) starts fresh when the branch is not on origin
                // yet, as the run's first Job did: only an answering round needs the branch.
                if !rec.held_for_review()
                    && git::branch_on_origin(&self.settings.root, &rec.repo, &rec.branch)
                        != Some(true)
                {
                    return Err(Refusal::State(format!(
                        "{run_id}'s worktree was removed and its branch {} is not on origin, so \
                         there is nothing to continue from",
                        rec.branch
                    )));
                }
            } else {
                let point = git::restore_point(
                    &self.settings.root,
                    &rec.repo,
                    &self.clone_url(&rec.repo),
                    &rec.branch,
                    &rec.run_id,
                    &rec.saved_refs,
                )
                .map_err(|e| Refusal::State(format!("{run_id}: {e}")))?;
                restored_note = point.continue_note();
            }
        }
        Ok(restored_note)
    }

    /// [`HostRuns::queue_round_with`] once [`HostRuns::prepare_round`] has run for `rec`. The
    /// caller holds the gate and read `rec` under it.
    fn queue_round_prepared(
        &self,
        rec: &RunRecord,
        text: &str,
        auto: Option<&str>,
        restored_note: Option<String>,
        also: impl FnOnce(&mut RunRecord, u32),
    ) -> Result<RunRecord, Refusal> {
        let run_id = rec.run_id.as_str();
        let dir = self.settings.run_dir(run_id);
        let mut text = match &restored_note {
            Some(note) => format!("{text}\n\n{note}"),
            None => text.to_string(),
        };
        // THE HOLD: until a reviewed run's review is handed off, every Studio round but the
        // hand off itself is told not to merge, once. A cloud round is held by its Job's
        // `REVIEW` mode instead ([`crate::devjob::cloud::record_job`]).
        if rec.held_for_review() && auto != Some(AUTO_REVIEW) && !rec.on_cloud() {
            let hold = if is_local_repo(&rec.repo) {
                review::REVIEWED_RUN_SENTENCE_LOCAL
            } else {
                review::REVIEWED_RUN_SENTENCE
            };
            if !text.trim_end().ends_with(hold) {
                text = format!("{}\n\n{hold}", text.trim_end());
            }
        }
        let text = text.as_str();
        let now = rfc(now_ms());
        // NOTHING LOST: a message the hook never delivered (the round ended first, or the agent
        // takes none mid-round) goes at the head of this round's text, in the order sent.
        let marks = if rec.on_cloud() {
            BTreeMap::new()
        } else {
            mailbox::delivered_marks(&dir.join(mailbox::MAILBOX_DIR))
        };
        let mut carried: Vec<String> = Vec::new();
        let rec = update_run(&dir, |r| {
            let n = r.rounds.len() as u32 + 1;
            apply_marks(r, &marks);
            let waiting: Vec<&mut RunMessage> =
                r.messages.iter_mut().filter(|m| m.waiting()).collect();
            // The bridge's own message to merge the base goes with them but is not repeated: the
            // round starts with that merge.
            let head = mailbox::render_all(
                waiting
                    .iter()
                    .filter(|m| !m.merge_base)
                    .map(|m| m.text.as_str()),
            );
            for m in waiting {
                m.carried_to_round = Some(n);
                m.channel = mailbox::CHANNEL_NEXT_ROUND.to_string();
                carried.push(m.file_name());
            }
            let head = (!head.is_empty()).then_some(head);
            // EVERY ROUND MERGES THE BASE FIRST (DJ81), once; a `local/` repository has no remote.
            let text = match (&head, is_local_repo(&r.repo)) {
                (_, false) => {
                    mergebase::with_merge_base_first(text, mergebase::base_of(r), head.as_deref())
                }
                (Some(h), true) => format!("{h}\n\n{text}"),
                (None, true) => text.to_string(),
            };
            r.rounds.push(Round {
                n,
                text: Some(text),
                queued_at: now.clone(),
                auto: auto.map(str::to_string),
                ..Round::default()
            });
            // An answer ends a wait for a merge; the merge's own round says so in `also`.
            if r.status == RunStatus::AwaitingMerge {
                if let Some(w) = r.merge_wait.as_mut() {
                    w.end(MERGE_WAIT_ANSWERED, &now);
                }
            }
            r.clear_answered();
            r.archived_at = None;
            r.archived_reason = None;
            r.status = RunStatus::Queued;
            r.queued_at = Some(now.clone());
            // A run on the cloud takes its next round there.
            r.waiting_for = r.on_cloud().then(|| WAITING_CLOUD.to_string());
            r.stalled_since = None;
            r.disk_pushed = false;
            r.resume_at = None;
            // A closed run that is answered is open again.
            r.closed_reason = None;
            r.closed_at = None;
            if auto == Some(AUTO_RESTART) {
                r.restart_resumed = true;
            }
            // Any new round ends a red `main`'s hold; the held round's own sets it in `also`.
            r.main_red = None;
            also(r, n);
        })
        .map_err(Refusal::Internal)?;
        // Out of the mailbox, so the hook of the round that now carries them in its text never
        // hands them over a second time.
        for name in &carried {
            let _ = std::fs::remove_file(dir.join(mailbox::MAILBOX_DIR).join(name));
        }
        eprintln!(
            "jesse-bridge: hostrun {} {run_id} round {}",
            match auto {
                Some(a) => format!("AUTO ROUND ({a})"),
                None => "REPLY".to_string(),
            },
            rec.rounds.len()
        );
        Ok(rec)
    }

    /// Queue the watcher's round on every run paused for the usage limit whose `resume_at` has
    /// come.
    pub fn resume_due(&self, now: u64) {
        let _gate = lock(&self.gate);
        for (_, r) in self.runs() {
            if r.status != RunStatus::Paused || ms_opt(&r.resume_at).is_some_and(|t| t > now) {
                continue;
            }
            if let Err(e) = self.queue_round_locked(&r.run_id, CONTINUE_TEXT, Some(AUTO_LIMIT)) {
                eprintln!(
                    "jesse-bridge: hostrun {}: the usage limit round could not be queued: {}",
                    r.run_id,
                    e.message()
                );
                // Try again in an hour rather than at every pass.
                let at = rfc(now.saturating_add(LIMIT_RETRY_MS));
                let _ = update_run(&self.settings.run_dir(&r.run_id), |x| {
                    x.resume_at = Some(at.clone())
                });
            }
        }
    }

    /// The merge watch, one step of the watcher's pass: every `awaiting_merge` run whose pull
    /// request was not read in the last [`MERGE_CHECK_EVERY_MS`], and has no check still in
    /// flight, gets a check of its own on its own task ([`HostRuns::check_merge`]). The pass
    /// never waits for one, so a `gh` that hangs holds up only its own run's watch: every other
    /// run's check, the usage limit resume, the queue and the next pass go on. No total cap:
    /// the wait ends only on a merge, a close of the pull request, or the run leaving
    /// `awaiting_merge` (a reply, a close, an archive).
    pub fn start_merge_checks(self: &Arc<Self>, now: u64) {
        let mut inflight = lock(&self.merge_checks);
        inflight.retain(|_, h| !h.is_finished());
        for (dir, r) in self.runs() {
            if r.status != RunStatus::AwaitingMerge || inflight.contains_key(&r.run_id) {
                continue;
            }
            let Some(w) = r.merge_wait.clone() else {
                continue;
            };
            if ms_opt(&w.last_check_at)
                .is_some_and(|t| now.saturating_sub(t) < MERGE_CHECK_EVERY_MS)
            {
                continue;
            }
            let this = self.clone();
            let id = r.run_id.clone();
            inflight.insert(
                id,
                tokio::spawn(async move { this.check_merge(dir, r, w, now).await }),
            );
        }
    }

    /// Wait for every merge check in flight, and for any it leads to. For tests, which need a
    /// pass's checks to have answered before they look.
    #[cfg(test)]
    pub async fn merge_checks_settled(&self) {
        loop {
            let handles: Vec<_> = lock(&self.merge_checks).drain().map(|(_, h)| h).collect();
            if handles.is_empty() {
                return;
            }
            for h in handles {
                let _ = h.await;
            }
        }
    }

    /// One read of one waiting run's pull request. Open: nothing changes but the check time,
    /// and a "Merge needed" push goes out on the first check and then once
    /// [`MERGE_PUSH_EVERY_MS`] has passed since the last. Merged, with its time and commit:
    /// the run's next round is queued exactly as a reply is ([`HostRuns::queue_round_with`]),
    /// with [`merged_text`], and the queue is pumped as [`HostRuns::reply_and_pump`] pumps it.
    /// Merged before the round that set the wait ended, or already sent to the run: the run is
    /// `reported`, its Inbox report restated and the push its round held back sent, and not
    /// resumed ([`merge_already_known`]).
    /// Merged without them yet: asked again at the next check. Closed: the run is
    /// `needs_you`, with one push. A read that fails is logged and asked again at the next
    /// check; it never changes the run, though the first push still goes out so Jeremy hears.
    async fn check_merge(self: Arc<Self>, dir: PathBuf, rec: RunRecord, w: MergeWait, now: u64) {
        let run_id = rec.run_id.clone();
        let forge = self.forge.clone();
        let url = w.url.clone();
        let got = tokio::task::spawn_blocking(move || forge.pull_merge(&url))
            .await
            .unwrap_or_else(|e| Err(format!("the check task failed: {e}")));
        let checked = rfc(now);
        let still = |r: &RunRecord| still_waiting(r, &w.url);
        // Merged, with both facts the resume message carries: anything less is asked again.
        let merged = match &got {
            Ok(PullMerge {
                state: PrState::Merged,
                merged_at: Some(at),
                merge_commit: Some(sha),
                ..
            }) => Some((at.clone(), sha.clone())),
            _ => None,
        };
        let open_or_unread = match &got {
            Ok(p) if p.state == PrState::Open => true,
            Ok(p) if p.state == PrState::Merged && merged.is_none() => {
                eprintln!(
                    "jesse-bridge: hostrun {run_id}: {} is merged but GitHub gave no merge time \
                     or commit yet (asking again in {} minutes)",
                    w.url,
                    MERGE_CHECK_EVERY_MS / 60_000
                );
                true
            }
            Ok(_) => false,
            Err(e) => {
                eprintln!(
                    "jesse-bridge: hostrun {run_id}: could not read {} (asking again in {} \
                     minutes): {e}",
                    w.url,
                    MERGE_CHECK_EVERY_MS / 60_000
                );
                true
            }
        };
        if open_or_unread {
            let is_open = matches!(&got, Ok(p) if p.state == PrState::Open);
            // The first push goes out whatever GitHub answered, unless it said merged; a later
            // one only while it is known to be open.
            let push_due = match ms_opt(&w.last_push_at) {
                None => got.as_ref().map_or(true, |p| p.state != PrState::Merged),
                Some(t) => is_open && now.saturating_sub(t) >= MERGE_PUSH_EVERY_MS,
            };
            let title = got.as_ref().ok().and_then(|p| p.title.clone());
            let mut push = None;
            {
                let _gate = lock(&self.gate);
                let _ = update_run(&dir, |r| {
                    if !still(r) {
                        return;
                    }
                    if let Some(x) = r.merge_wait.as_mut() {
                        x.last_check_at = Some(checked.clone());
                        if title.is_some() {
                            x.title = title.clone();
                        }
                        if push_due {
                            x.last_push_at = Some(checked.clone());
                        }
                    }
                    if push_due {
                        if let Some(x) = &r.merge_wait {
                            push = Some(merge_push_body(r, x));
                        }
                    }
                });
            }
            if let Some(body) = push {
                eprintln!(
                    "jesse-bridge: hostrun {run_id} AWAITING MERGE {}: push sent",
                    w.url
                );
                self.send_effects(vec![Effect::Push {
                    title: MERGE_PUSH_TITLE.into(),
                    body,
                    run_id: run_id.clone(),
                }])
                .await;
            }
            return;
        }
        if let Some((at, sha)) = merged {
            let text = merged_text(&w.url, &at, &sha);
            let ended = format!("merged {}", merged_facts(&at, &sha));
            let this = self.clone();
            let id = run_id.clone();
            let url = w.url.clone();
            let res = tokio::task::spawn_blocking(move || {
                let _gate = lock(&this.gate);
                // Read again under the gate: a reply or a close since the check wins, and the
                // decision below is made on the wait as it stands now, in the same hold of the
                // gate as what it does.
                let rec = match this.get(&id) {
                    Some(r) if still_waiting(&r, &url) => r,
                    _ => return Ok(MergeStep::Gone),
                };
                // A merge the run already knows of ([`merge_already_known`]) settles it as
                // `reported` instead of resuming it. The pull request's merge state is read here, by
                // the watch, so finishing a round adds no read of it to the round's end.
                let known = rec
                    .merge_wait
                    .as_ref()
                    .is_some_and(|x| merge_already_known(&rec, x, &at, &sha));
                if !known {
                    return this
                        .queue_round_with(&id, &text, Some(AUTO_MERGE), |r, _| {
                            if let Some(x) = r.merge_wait.as_mut() {
                                x.last_check_at = Some(checked.clone());
                                x.ended = Some(ended.clone());
                                x.ended_at = Some(checked.clone());
                            }
                        })
                        .map(|_| MergeStep::Resumed);
                }
                let mut report_path = None;
                update_run(&this.settings.run_dir(&id), |r| {
                    r.status = RunStatus::Reported;
                    if let Some(cur) = r.round_mut() {
                        cur.outcome = Some(RunStatus::Reported);
                        report_path = cur.report_path.clone();
                    }
                    if let Some(x) = r.merge_wait.as_mut() {
                        x.last_check_at = Some(checked.clone());
                        x.end(&ended, &checked);
                    }
                })
                .map_err(Refusal::Internal)?;
                Ok(MergeStep::Settled {
                    body: format!(
                        "{}: {url} was already merged {}",
                        run_and_item(&rec),
                        merged_facts(&at, &sha)
                    ),
                    report_path,
                })
            })
            .await
            .unwrap_or_else(|e| Err(Refusal::Internal(e.to_string())));
            match res {
                Ok(MergeStep::Resumed) => {
                    eprintln!(
                        "jesse-bridge: hostrun {run_id} MERGED {}: resuming in its session",
                        w.url
                    );
                    let effects = self.pump_blocking().await;
                    self.send_effects(effects).await;
                    self.wake();
                }
                Ok(MergeStep::Settled { body, report_path }) => {
                    eprintln!(
                        "jesse-bridge: hostrun {run_id} REPORTED: {} merged before its round \
                         ended or was already sent; not resumed",
                        w.url
                    );
                    // The round's Inbox report was written as `awaiting merge`: it now says
                    // what the run came to. Its strand turn went out when the round finished.
                    if let Some(rel) = report_path {
                        self.restate_report_outcome(&run_id, &rel, RunStatus::Reported)
                            .await;
                    }
                    self.send_effects(vec![Effect::Push {
                        title: format!("Run {run_id} {}", RunStatus::Reported.outcome()),
                        body,
                        run_id: run_id.clone(),
                    }])
                    .await;
                }
                Ok(MergeStep::Gone) => {}
                Err(e) => eprintln!(
                    "jesse-bridge: hostrun {run_id}: {} merged but the run could not be \
                     resumed or settled (trying again at the next check): {}",
                    w.url,
                    e.message()
                ),
            }
            return;
        }
        // Closed without merging.
        let why = format!("{} was closed without merging", w.url);
        let mut changed = None;
        {
            let _gate = lock(&self.gate);
            let _ = update_run(&dir, |r| {
                if !still(r) {
                    return;
                }
                r.status = RunStatus::NeedsYou;
                if let Some(x) = r.merge_wait.as_mut() {
                    x.last_check_at = Some(checked.clone());
                    x.end(&why, &checked);
                }
                r.note_attention(now, &why, Some(w.url.clone()));
                changed = Some(());
            });
        }
        if changed.is_some() {
            self.alert_now(now).await;
        }
    }

    /// Put the message `m`, already on the record `rec`, into the run's ConfigMap when it is on
    /// the cloud. A Studio run's is in its mailbox already ([`HostRuns::queue_message_locked`]).
    async fn steer_cloud(&self, rec: &RunRecord, m: &RunMessage) -> Result<(), String> {
        if !rec.on_cloud() {
            return Ok(());
        }
        match self.cloud_jobs.get() {
            Some(c) => {
                c.steer(&rec.run_id, &m.file_name(), &mailbox::body(&m.mail()))
                    .await
            }
            None => Err("the cloud host is not attached to this bridge".to_string()),
        }
    }

    /// Reply, then start what the queue allows.
    pub async fn reply_and_pump(
        self: &Arc<Self>,
        run_id: &str,
        text: &str,
    ) -> Result<RunRecord, Refusal> {
        self.reply_full_and_pump(run_id, text)
            .await
            .map(|o| o.record)
    }

    /// [`HostRuns::reply_and_pump`], saying what it did ([`ReplyOutcome`]). A message to a
    /// running cloud run is patched into its ConfigMap here; one the cloud refuses goes to the
    /// next round instead, and the outcome says so.
    pub async fn reply_full_and_pump(
        self: &Arc<Self>,
        run_id: &str,
        text: &str,
    ) -> Result<ReplyOutcome, Refusal> {
        let this = self.clone();
        let (id, t) = (run_id.to_string(), text.to_string());
        let mut out = tokio::task::spawn_blocking(move || this.reply_to(&id, &t))
            .await
            .map_err(|e| Refusal::Internal(format!("the reply task failed: {e}")))??;
        if let Some(m) = out.message.clone() {
            if m.channel == mailbox::CHANNEL_TOOL_CALL {
                if let Err(e) = self.steer_cloud(&out.record, &m).await {
                    eprintln!(
                        "jesse-bridge: hostrun {run_id}: message {} not sent to the cloud: {e}",
                        m.id
                    );
                    let dir = self.settings.run_dir(&out.record.run_id);
                    if let Ok(rec) = update_run(&dir, |r| {
                        if let Some(x) = r.messages.iter_mut().find(|x| x.id == m.id) {
                            x.channel = mailbox::CHANNEL_NEXT_ROUND.to_string();
                        }
                    }) {
                        out.message = rec.messages.iter().find(|x| x.id == m.id).cloned();
                        out.record = rec;
                    }
                    out.cloud_error = Some(e);
                }
            }
            self.wake();
            return Ok(out);
        }
        let effects = self.pump_blocking().await;
        self.send_effects(effects).await;
        self.wake();
        if out.record.on_cloud() {
            if let Some(c) = self.cloud_jobs.get() {
                c.wake();
            }
        }
        out.record = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))?;
        Ok(out)
    }

    /// Cancel: a queued run simply becomes `cancelled`; a running one gets SIGTERM to its process
    /// group now and SIGKILL after [`CANCEL_GRACE_MS`] (the watcher's), and its round is reported
    /// as cancelled from whatever it has.
    pub fn cancel(&self, run_id: &str) -> Result<RunRecord, Refusal> {
        let _gate = lock(&self.gate);
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))?;
        let dir = self.settings.run_dir(run_id);
        let now = rfc(now_ms());
        match rec.status {
            RunStatus::Queued | RunStatus::Paused => update_run(&dir, |r| {
                r.status = RunStatus::Cancelled;
                r.waiting_for = None;
                r.resume_at = None;
                r.finished_at = Some(now.clone());
                if let Some(cur) = r.round_mut() {
                    cur.outcome = Some(RunStatus::Cancelled);
                    cur.cancel_requested_at = Some(now.clone());
                    cur.finished_at = Some(now.clone());
                    cur.notified = true;
                }
            })
            .map_err(Refusal::Internal),
            // A review in flight: the run is cancelled now and the review is recorded as such;
            // the review task, when its reviewer answers, finds the run no longer reviewing and
            // drops what it got. Nothing reaches the session.
            RunStatus::Reviewing => {
                let updated = update_run(&dir, |r| {
                    r.status = RunStatus::Cancelled;
                    r.finished_at = Some(now.clone());
                    for v in r.reviews.iter_mut() {
                        if matches!(v.status, ReviewStatus::Running | ReviewStatus::Ready) {
                            v.status = ReviewStatus::Failed;
                            v.error = Some("the run was cancelled".into());
                            v.finished_at = Some(now.clone());
                        }
                    }
                })
                .map_err(Refusal::Internal)?;
                eprintln!("jesse-bridge: hostrun CANCEL {run_id} (during its review)");
                Ok(updated)
            }
            // On the cloud: marked here; its Job is stopped by [`HostRuns::cancel_on_cloud`].
            RunStatus::Running if rec.on_cloud() => {
                let updated = update_run(&dir, |r| {
                    if let Some(cur) = r.round_mut() {
                        cur.cancel_requested_at.get_or_insert(now.clone());
                    }
                })
                .map_err(Refusal::Internal)?;
                eprintln!("jesse-bridge: hostrun CANCEL {run_id} (on the cloud)");
                Ok(updated)
            }
            RunStatus::Running => {
                if rec.round().is_some_and(|r| r.cancel_requested_at.is_some()) {
                    return Ok(rec);
                }
                let updated = update_run(&dir, |r| {
                    if let Some(cur) = r.round_mut() {
                        cur.cancel_requested_at = Some(now.clone());
                    }
                })
                .map_err(Refusal::Internal)?;
                match rec.pgid {
                    Some(pg) => {
                        sys::signal_group(pg, libc::SIGTERM);
                    }
                    None => {
                        let _ = self.launcher.bootout(&self.settings.label(run_id));
                    }
                }
                eprintln!("jesse-bridge: hostrun CANCEL {run_id}");
                Ok(updated)
            }
            other => Err(Refusal::State(format!(
                "{run_id} is {}; only a queued, running, paused or reviewing run can be cancelled",
                other.label()
            ))),
        }
    }

    /// Every run id on disk, in any state: a cloud run takes none of them.
    pub fn run_ids(&self) -> Vec<String> {
        self.runs().into_iter().map(|(_, r)| r.run_id).collect()
    }

    /// The first queued run in [`queue_order`] a free cloud slot may take, already taken: one
    /// asked for the cloud (`host: "cloud"`), or one that may run on either host (`any`) and
    /// waits for a Studio slot without ever having started ([`drainable`]). A record from
    /// before 0.226.0 has no `host`; its draft's `devjob-host: any` stands in. The run keeps its
    /// id and its record: it becomes `running`, on the cloud (`cloud.taken_at`), under the
    /// queue's gate, so the pump cannot start it as well. The caller names its Job
    /// ([`HostRuns::note_job`]) or gives it back ([`HostRuns::return_from_cloud`]). `None` when
    /// nothing qualifies.
    pub fn take_for_cloud(&self, notes_root: &Path) -> Option<RunRecord> {
        self.take_for_cloud_at(notes_root, now_ms())
    }

    /// [`HostRuns::take_for_cloud`] at `now`.
    ///
    /// While the cloud's usage limit hold is on ([`CloudLimit`]) nothing new is taken: only one
    /// held run whose `resume_at` has come, the first in [`queue_order`], as the hold's probe,
    /// and none while a probe is out. A run the Studio may start waits for the Studio meanwhile.
    pub fn take_for_cloud_at(&self, notes_root: &Path, now: u64) -> Option<RunRecord> {
        self.take_for_cloud_in(notes_root, now, crate::devjob::cloud::MAIN_POOL)
    }

    /// [`HostRuns::take_for_cloud_at`] for a slot of pool `pool` (DJ55). The hold, its probe and
    /// a failed credential are the pool's own: while `pool` is held it takes only its own
    /// probe, and a pool that is not held takes the queue as it comes, a run another pool holds
    /// among them (its state is its branch's, not the pool's), which then keeps that pool held
    /// until the run's `resume_at`. A run pinned to another pool (`host: "cloud:<pool>"`) is
    /// passed over. The run's record, and its round, name the pool.
    pub fn take_for_cloud_in(&self, notes_root: &Path, now: u64, pool: &str) -> Option<RunRecord> {
        let _gate = lock(&self.gate);
        self.unpin_from_reserved_locked();
        let mut runs = self.runs();
        if !self.release_main_red_locked(&runs).is_empty() {
            runs = self.runs();
        }
        let holding = self.pool_held_in(&runs, pool, now);
        self.mark_waits(&runs, now);
        let mine = |r: &RunRecord| r.cloud_limit().is_some_and(|l| pool_name(&l.pool) == pool);
        let probe_out = runs.iter().any(|(_, r)| {
            r.status == RunStatus::Running && mine(r) && r.cloud_limit().is_some_and(|l| l.probe)
        });
        // Whether the Studio's Claude is paused: with pacing, whether Claude may stand in as a
        // reviewer for a Codex author, since the Studio's reviewers review cloud runs too.
        let studio_paused = runs.iter().any(|(_, r)| r.status == RunStatus::Paused);
        let all = runs.clone();
        let mut queued: Vec<(PathBuf, RunRecord)> = runs
            .into_iter()
            .filter(|(_, r)| r.status == RunStatus::Queued)
            .collect();
        let ranks = self.queue_ranks(queued.iter().map(|(_, r)| r), now);
        queued.sort_by(|a, b| queue_order_ranked(&a.1, &b.1, &ranks));
        let due = |r: &RunRecord| mine(r) && ms_opt(&r.resume_at).is_none_or(|t| t <= now);
        let released = |r: &RunRecord| mine(r) && r.cloud_limit().is_some_and(|l| l.released);
        // A run a reply released goes first, whichever other held runs are due too.
        let prefer_released = holding && queued.iter().any(|(_, r)| due(r) && released(r));
        // Pacing on the cloud's account: nothing new is taken but a run Jeremy overrode it for.
        // A run only the cloud may start says so; the reactive hold's own runs keep its word.
        let paced = self.pace_hold_now(PaceAccount::Cloud, now);
        if let Some(h) = &paced {
            let until = rfc(h.until_ms);
            for (dir, _) in queued.iter().filter(|(_, r)| {
                r.host == RunHost::Cloud
                    && r.cloud_limit().is_none()
                    && !r.pace_override
                    && !r.claude_free()
                    && (r.waiting_for.as_deref() != Some(WAITING_PACING)
                        || r.resume_at.as_deref() != Some(until.as_str()))
            }) {
                let _ = update_run(dir, |x| {
                    if x.status == RunStatus::Queued && x.cloud_limit().is_none() {
                        x.waiting_for = Some(WAITING_PACING.to_string());
                        x.resume_at = Some(until.clone());
                    }
                });
            }
        }
        // A `land_rounds_only` pool (DJ74) takes only a round finishing work on an open pull
        // request: a new run, or a round of a run with none, waits for another pool.
        // While any pool is, each Job taken records its kind for the trial's numbers.
        let (reserved, trial) = {
            let pools = lock(&self.cloud_pools);
            (
                pools.iter().any(|p| p.name == pool && p.land_rounds_only),
                pools.iter().any(|p| p.land_rounds_only),
            )
        };
        // No overflow agent could take a run this pass ([`HostRuns::pick_cloud_round_author`]).
        let mut no_overflow = false;
        for (dir, r) in queued {
            if !r.may_go_to_pool(pool) || (reserved && !r.is_pull_round()) {
                continue;
            }
            // Held for a red `main` (DJ77).
            if Self::mark_main_red_wait(&dir, &r) || self.mark_ci_pause_wait(&dir, &r) {
                continue;
            }
            // What holds Claude in the cloud for this run: the usage limit hold (all but the
            // probe it takes, none while one is out), or pacing.
            let claude_held = (holding
                && (probe_out || !due(&r) || (prefer_released && !released(&r))))
                || (paced.is_some() && !r.pace_override);
            // Only a Claude round waits on Claude (DJ45, as on the Studio): a Gemini run or one
            // asked for Codex or Kimi by name never does, and an `any` run picks its round's
            // author at every round start (DJ57): Claude when Claude is not held, else its
            // current cloud overflow agent while available, else the first available one, else
            // it waits as a Claude run does.
            let pinned = r.pinned_author();
            let mut round_as: Option<author::Author> = None;
            let waits = if r.cloud_gemini() {
                false
            } else if let Some(a) = pinned {
                a == author::Author::Claude && claude_held
            } else if !claude_held {
                round_as = Some(author::Author::Claude);
                false
            } else if r.cloud_limit().is_some() {
                // The round the usage limit refused is the hold's own: it waits for its reset
                // and is the hold's probe on Claude, as a paused Studio run resumes on Claude.
                true
            } else {
                let named = r.source_of_reviewers() == review::SOURCE_EXPLICIT;
                if !(no_overflow && !named) && cloud_may_take(&r, notes_root) {
                    round_as = self.pick_cloud_round_author(&r, &all, now, pool);
                    no_overflow |= round_as.is_none() && !named;
                }
                round_as.is_none()
            };
            if waits {
                continue;
            }
            if !cloud_may_take(&r, notes_root) {
                continue;
            }
            // The round's author is recorded before it is taken, as on the Studio: a Codex or
            // Kimi run's at its first start, an `any` run's whenever it changes, with its launch
            // material and its own reviewer stood down. Not recorded, not taken.
            let held_text =
                claude_held.then(|| cloud_claude_held_text(holding, paced.as_ref(), now));
            if let Some(c) = round_change(&r, pinned, round_as, held_text.as_deref()) {
                let a = c.author;
                // A first start on an overflow agent keeps its reviewers as asked, for a
                // credential that fails before its author ran ([`HostRuns::cloud_credential_failed`]).
                if c.first && c.why.is_some() {
                    let snapshot = ReviewerSnapshot::of(&r);
                    if let Err(e) = update_run(&dir, |x| {
                        if let Some(c) = x.cloud.as_mut() {
                            c.reviewers_before_author = Some(snapshot.clone());
                        }
                    }) {
                        eprintln!("jesse-bridge: hostrun {}: not taken: {e}", r.run_id);
                        continue;
                    }
                }
                let studio_held =
                    studio_paused || self.pace_hold_now(PaceAccount::Studio, now).is_some();
                let launch = (a != author::Author::Claude).then(|| self.cloud_launch(a));
                match self.fix_author_with(
                    &dir,
                    a,
                    launch,
                    c.why.clone(),
                    c.reason.clone(),
                    studio_held,
                ) {
                    Ok(_) => {
                        if c.first {
                            lock(&self.cloud_overflow)
                                .started
                                .insert(r.run_id.clone(), c.why.clone());
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "jesse-bridge: hostrun {}: could not record its author {}, not \
                             taken: {e}",
                            r.run_id,
                            a.id()
                        );
                        continue;
                    }
                }
            }
            // What the round is told of a red `main` (DJ77), fixed as it is taken.
            let main_note = self.main_red_note(&r.repo, now);
            let now = rfc(now);
            let mut took = false;
            let rec = update_run(&dir, |x| {
                if x.status != RunStatus::Queued
                    || !(x.host == RunHost::Cloud || drainable(x) || x.on_cloud())
                {
                    return;
                }
                if x.waiting_for.as_deref() == Some(WAITING_PACING) {
                    x.resume_at = None;
                }
                x.pace_override = false;
                settle_start_turn(x);
                x.status = RunStatus::Running;
                x.waiting_for = None;
                x.started_at = Some(now.clone());
                x.error = None;
                if let Some(cur) = x.round_mut() {
                    // A round taken again: its earlier Job stays counted where it ran (DJ74).
                    if trial {
                        cur.keep_attempt(&now);
                    }
                    cur.started_at = Some(now.clone());
                    cur.main_red_note = main_note.clone();
                    // The round the usage limit held, tried again.
                    if cur.outcome == Some(RunStatus::Held) {
                        cur.finished_at = None;
                        cur.outcome = None;
                    }
                }
                // A Gemini run's round has no [`author::Author`]: Gemini is the cloud's own.
                let author = (!x.cloud_gemini()).then(|| x.author());
                let kind = trial.then(|| x.cloud_job_kind());
                if let Some(cur) = x.round_mut() {
                    cur.pool = Some(pool.to_string());
                    cur.author = author;
                    if kind.is_some() {
                        cur.kind = kind;
                    }
                }
                let resume_ms = ms_opt(&x.resume_at);
                let part = x.cloud.get_or_insert_with(CloudPart::default);
                part.taken_at = Some(now.clone());
                part.pool = Some(pool.to_string());
                // Held by another pool's account: this pool's is not, so the run goes, and that
                // pool stays held until the run's reset.
                let other = part
                    .limit
                    .as_ref()
                    .map(|l| pool_name(&l.pool).to_string())
                    .filter(|p| p != pool);
                if let Some(other) = other {
                    part.limit = None;
                    x.resume_at = None;
                    if let Some(until) = resume_ms {
                        part.left_holds.retain(|h| h.pool != other);
                        part.left_holds.push(PoolHold {
                            pool: other.clone(),
                            until: rfc(until),
                        });
                    }
                } else if let Some(l) = part.limit.as_mut().filter(|_| holding) {
                    l.probe = true;
                    l.released = false;
                    l.agent_seen_at = None;
                    x.resume_at = None;
                }
                // A further round runs as a Job of its own, named once it is made.
                part.job_name = None;
                took = true;
            })
            .ok()?;
            if took {
                eprintln!(
                    "jesse-bridge: hostrun {}: taken by a cloud slot{}{}",
                    rec.run_id,
                    if pool == crate::devjob::cloud::MAIN_POOL {
                        String::new()
                    } else {
                        format!(" of pool {pool}")
                    },
                    if rec.cloud_limit().is_some_and(|l| l.probe) {
                        " as the probe of the cloud's usage limit"
                    } else if let Some(a) = rec.author.filter(|_| holding) {
                        match a {
                            author::Author::Codex => " on Codex while Claude is held",
                            _ => " on Kimi while Claude is held",
                        }
                    } else {
                        ""
                    }
                );
                return Some(rec);
            }
        }
        None
    }

    /// The run ids the cloud's Jobs carry now: a new run takes none of them.
    pub fn set_cloud_ids(&self, ids: HashSet<String>) {
        *lock(&self.cloud_ids) = ids;
    }

    /// Runs a cloud slot took whose Job was never named: the bridge stopped between taking one
    /// and naming its Job. The cloud adopts the Job it finds for each, else queues it again.
    pub fn unnamed_on_cloud(&self) -> Vec<RunRecord> {
        self.runs()
            .into_iter()
            .map(|(_, r)| r)
            .filter(|r| {
                r.status == RunStatus::Running
                    && r.on_cloud()
                    && r.cloud.as_ref().is_some_and(|c| c.job_name.is_none())
            })
            .collect()
    }

    /// The prompt a run was created with (`section.md`): what a cloud run's Job is given.
    pub fn section_of(&self, run_id: &str) -> Result<String, String> {
        if !valid_run_id(run_id) {
            return Err(format!("{run_id:?} cannot name a run"));
        }
        std::fs::read_to_string(self.settings.run_dir(run_id).join(SECTION_MD))
            .map_err(|e| format!("{run_id}'s {SECTION_MD} is unreadable: {e}"))
    }

    /// Name the Job a run [`HostRuns::take_for_cloud`] took runs as, and the branch it pushes.
    /// Answers the record: when a cancel came in meanwhile (`cancel_requested_at`), the caller
    /// stops the Job it just made.
    pub fn note_job(&self, run_id: &str, job: &str, branch: &str) -> Option<RunRecord> {
        self.note_job_given(run_id, job, branch, None)
    }

    /// [`HostRuns::note_job`], and in the same write the model the Job was given (DJ72,
    /// [`CloudPart::job_model`]; `None` clears an earlier Job's), so a bridge that stops in
    /// between never leaves a named Job without its model.
    pub fn note_cloud_job(
        &self,
        run_id: &str,
        job: &str,
        branch: &str,
        model: Option<&str>,
    ) -> Option<RunRecord> {
        self.note_job_given(run_id, job, branch, Some(model))
    }

    /// [`HostRuns::note_job`]; `model` `Some` also sets [`CloudPart::job_model`].
    fn note_job_given(
        &self,
        run_id: &str,
        job: &str,
        branch: &str,
        model: Option<Option<&str>>,
    ) -> Option<RunRecord> {
        let _gate = lock(&self.gate);
        update_run(&self.settings.run_dir(run_id), |x| {
            if !x.on_cloud() {
                return;
            }
            x.branch = branch.to_string();
            let (n, at) = (x.round().map(|r| r.n).unwrap_or(1), rfc(now_ms()));
            delivered_with_round(x, n, &at);
            if let Some(c) = x.cloud.as_mut() {
                c.job_name = Some(job.to_string());
                if !c.jobs.iter().any(|j| j == job) {
                    c.jobs.push(job.to_string());
                }
                if let Some(m) = model {
                    c.job_model = m.map(str::to_string);
                }
            }
        })
        .ok()
    }

    /// Give a run back to the queue when the cloud could not make its Job (kc1 did not answer,
    /// say): queued again at its old place, with the reason in `error`. A run already named a
    /// Job is not given back.
    pub fn return_from_cloud(&self, run_id: &str, why: &str) {
        let _gate = lock(&self.gate);
        let res = update_run(&self.settings.run_dir(run_id), |x| {
            let unnamed = x.cloud.as_ref().is_some_and(|c| c.job_name.is_none());
            if x.status != RunStatus::Running || !x.on_cloud() || !unnamed {
                return;
            }
            x.status = RunStatus::Queued;
            x.started_at = None;
            x.waiting_for = Some(WAITING_CLOUD.to_string());
            x.error = Some(format!("the cloud could not take it: {why}"));
            // A run whose earlier rounds ran on the cloud stays there: its branch, pull request
            // and checkpoint are the cloud's.
            if let Some(c) = x.cloud.as_mut().filter(|c| c.jobs.is_empty()) {
                c.taken_at = None;
            }
            forget_cloud_author(x);
            if let Some(cur) = x.round_mut() {
                cur.started_at = None;
            }
        });
        lock(&self.cloud_overflow).started.remove(run_id);
        eprintln!("jesse-bridge: hostrun {run_id}: back in the queue: {why}");
        if let Err(e) = res {
            eprintln!("jesse-bridge: hostrun {run_id}: {e}");
        }
        self.wake();
    }

    /// A run the cloud took but can never run (its prompt is gone, its repository is refused):
    /// a cloud run fails with the reason; an `any` run goes back to the queue as a Studio run.
    pub fn refused_by_cloud(&self, run_id: &str, why: &str) -> Option<RunRecord> {
        let _gate = lock(&self.gate);
        let now = rfc(now_ms());
        let rec = update_run(&self.settings.run_dir(run_id), |x| {
            let unnamed = x.cloud.as_ref().is_some_and(|c| c.job_name.is_none());
            if x.status != RunStatus::Running || !x.on_cloud() || !unnamed {
                return;
            }
            x.error = Some(format!("the cloud cannot run it: {why}"));
            let ran = x.cloud.as_ref().is_some_and(|c| !c.jobs.is_empty());
            if x.host == RunHost::Cloud || ran {
                x.status = RunStatus::Failed;
                x.finished_at = Some(now.clone());
                if let Some(cur) = x.round_mut() {
                    cur.finished_at = Some(now.clone());
                    cur.outcome = Some(RunStatus::Failed);
                    cur.notified = true;
                    // No Job was made: the pool trial counts none (DJ74).
                    cur.kind = None;
                }
            } else {
                forget_cloud_author(x);
                x.host = RunHost::Studio;
                x.cloud = None;
                x.status = RunStatus::Queued;
                x.started_at = None;
                if let Some(cur) = x.round_mut() {
                    cur.started_at = None;
                }
            }
        })
        .ok();
        lock(&self.cloud_overflow).started.remove(run_id);
        eprintln!("jesse-bridge: hostrun {run_id}: the cloud cannot run it: {why}");
        self.wake();
        rec
    }

    /// A Job the cloud ran for a run has ended and been reported ([`CloudEnd`]): the run's round
    /// ends with the report's path and outcome, and the run takes the outcome as its status. A
    /// capped Job that continues as a new one is the same run's next round, still running, on
    /// the new Job. `None` when no run owns the Job (one an earlier bridge created).
    pub fn cloud_ended(&self, end: &CloudEnd) -> Option<RunRecord> {
        let gate = lock(&self.gate);
        let runs = self.runs();
        let (dir, owner) = runs.iter().find(|(_, r)| r.owns_job(&end.job)).cloned()?;
        // A review this end opens is picked against the author of the round that made the head.
        let head_subs =
            if end.continued_as.is_none() && owner.starts_review(end.status, !end.no_work) {
                self.stand_down_for_head(&owner, || {
                    studio_paused_in(&runs)
                        || self.pace_hold_now(PaceAccount::Studio, now_ms()).is_some()
                })
            } else {
                Vec::new()
            };
        let now = rfc(now_ms());
        let lands = self.lands(&owner);
        // A land round whose work needs a normal round (DJ76): it ran out of its agent budget,
        // or its agent said so. Its next round is queued below as a normal one, so neither the
        // land sweep nor the attention list takes it up meanwhile.
        let handoff = end
            .wants_normal_round
            .clone()
            .filter(|_| end.continued_as.is_none() && land::land_budget(&owner).is_some())
            .filter(|_| !matches!(end.status, RunStatus::Cancelled | RunStatus::NeedsYou));
        // A pool is `land_rounds_only` (DJ74): the record keeps what the trial reads.
        let trial = lock(&self.cloud_pools).iter().any(|p| p.land_rounds_only);
        let mut changed = false;
        let mut reviewing = false;
        let mut probe_past = false;
        let mut probe_pool = crate::devjob::cloud::MAIN_POOL.to_string();
        let main_note = self.main_red_note(&owner.repo, now_ms());
        let rec = update_run(&dir, |x| {
            if x.status != RunStatus::Running
                || x.cloud.as_ref().and_then(|c| c.job_name.as_deref()) != Some(end.job.as_str())
            {
                return;
            }
            changed = true;
            // The pull request the round's last Job reported, or none: a later round of the run
            // finishes work on it, which a `land_rounds_only` pool takes
            // ([`RunRecord::is_pull_round`]). Kept whether or not a pool sets the key, so a run
            // that reported before the key was turned on qualifies once it is. A Job that only
            // continues as the next one reports nothing of the round yet.
            if end.continued_as.is_none() {
                let url = end
                    .pull_request
                    .clone()
                    .filter(|u| land::pull_of_repo(u, &x.repo));
                if let Some(c) = x.cloud.as_mut() {
                    c.pull_request = url;
                }
            }
            // The usage limit hold's probe ended some other way than refused (that is
            // [`HostRuns::cloud_held`]). Only a Job that reported (or ran to its time limit and
            // continues) got past the limit; one that failed or was cancelled says nothing of
            // it, so the next held run is the probe instead.
            if let Some(c) = x.cloud.as_mut().filter(|c| c.limit.is_some()) {
                probe_pool = pool_name(&c.limit.take().and_then(|l| l.pool)).to_string();
                probe_past = end.continued_as.is_some()
                    || !matches!(end.status, RunStatus::Failed | RunStatus::Cancelled);
            }
            // A reviewed run's first Job that pushed work, its pull request still a draft: the
            // run goes `reviewing`, as a Studio round does. One that asked a question is
            // reported as usual and stays Jeremy's to answer; its review runs meanwhile.
            if end.continued_as.is_none() && x.starts_review(end.status, !end.no_work) {
                reviewing = true;
                apply_stand_down(x, &head_subs);
                if end.status == RunStatus::NeedsYou {
                    x.push_start_cycle(&now);
                } else {
                    x.open_start_review(&now, None, None, end.status, &now);
                    if let Some(cur) = x.round_mut() {
                        cur.report_path = end.report_path.clone();
                    }
                    return;
                }
            }
            if end.continued_as.is_none() {
                let n = x.rounds.len() as u32;
                x.mark_answered(n, &now, &end.leaks);
            }
            if let Some(cur) = x.round_mut() {
                cur.finished_at = Some(now.clone());
                cur.report_path = end.report_path.clone();
                cur.outcome = Some(if end.continued_as.is_some() {
                    RunStatus::Failed
                } else {
                    end.status
                });
                cur.notified = true;
            }
            match &end.continued_as {
                Some(next) => {
                    // The same round going on as the next Job: the same author.
                    let n = x.rounds.len() as u32 + 1;
                    let author = (!x.cloud_gemini()).then(|| x.author());
                    // On the same pool: the pool trial counts it a Job started there (DJ74).
                    let pool = trial
                        .then(|| x.round().and_then(|r| r.pool.clone()))
                        .flatten();
                    let kind = pool.as_ref().map(|_| CloudJobKind::Continuation);
                    x.rounds.push(Round {
                        n,
                        queued_at: now.clone(),
                        started_at: Some(now.clone()),
                        auto: Some(AUTO_CONTINUATION.to_string()),
                        author,
                        pool,
                        kind,
                        main_red_note: main_note.clone(),
                        ..Round::default()
                    });
                    // Its prompt starts with the merge, so a message to merge the base still
                    // waiting is settled rather than handed to the next Job as well.
                    for m in x
                        .messages
                        .iter_mut()
                        .filter(|m| m.merge_base && m.waiting())
                    {
                        m.carried_to_round = Some(n);
                    }
                    if let Some(c) = x.cloud.as_mut() {
                        c.job_name = Some(next.clone());
                        if !c.jobs.iter().any(|j| j == next) {
                            c.jobs.push(next.clone());
                        }
                    }
                }
                None => {
                    x.status = end.status;
                    x.finished_at = Some(now.clone());
                    if end.error.is_some() {
                        x.error = end.error.clone();
                    }
                    if let Some(why) = &handoff {
                        if let Some(cur) = x.round_mut() {
                            cur.handed_off = Some(why.clone());
                        }
                    } else if settles_without_merge_wait(x.status) {
                        let report = end
                            .report_path
                            .as_ref()
                            .and_then(|p| std::fs::read_to_string(self.notes_root.join(p)).ok())
                            .unwrap_or_default();
                        x.note_attention(now_ms(), &report, end.pull_request.clone());
                    }
                    // A run that merges, reported with its pull request named and not held for
                    // its review: the land sweep reads that pull request at its next pass
                    // ([`land`]). GitHub is not asked here.
                    if let Some(url) = end
                        .pull_request
                        .as_deref()
                        .filter(|u| land::pull_of_repo(u, &x.repo))
                        .filter(|_| {
                            lands
                                && end.status == RunStatus::Reported
                                && !x.held_for_review()
                                && handoff.is_none()
                        })
                    {
                        x.landing = Some(Landing::after_round(x.landing.take(), url.to_string()));
                    }
                }
            }
        })
        .ok()?;
        if changed {
            eprintln!(
                "jesse-bridge: hostrun {}: its Job {} ended: {}",
                rec.run_id,
                end.job,
                match &end.continued_as {
                    Some(next) => format!("continuing as {next}"),
                    None if reviewing =>
                        format!("REVIEWING (reviewers {})", rec.reviewer_ids().join(", ")),
                    None => end.status.label().to_string(),
                }
            );
        }
        if probe_past {
            self.lift_cloud_limit_locked(&rec.run_id, &probe_pool);
        }
        // The normal round's preparation may ask origin: never under the gate.
        drop(gate);
        let rec = match handoff.filter(|_| changed) {
            Some(why) => self.queue_handoff(rec, &why, end.handoff_checkpoint.as_deref()),
            // Blocked by `main`'s red (DJ77): its next round waits for `main`.
            None => match end.blocked_main_red.as_ref().filter(|_| {
                changed
                    && end.continued_as.is_none()
                    && rec.status == RunStatus::Reported
                    && self.main_red_hold_on()
            }) {
                Some(named) => self.hold_for_main_red(rec, named),
                None => rec,
            },
        };
        if reviewing || settles_without_merge_wait(rec.status) || rec.status == RunStatus::Queued {
            self.wake();
        }
        Some(rec)
    }

    /// Queue the normal round a land round handed its work to (DJ76, [`land::AUTO_HANDOFF`]):
    /// any pool but a `land_rounds_only` one, the run's own priority. `checkpoint` is the commit
    /// a cloud Job's agent stopped at its budget saved its work at, as checked when the Job
    /// ended. The caller does not hold the gate: what the round needs from origin is read off it
    /// ([`HostRuns::prepare_round`]), as the land sweep does, then the round is queued under it
    /// only if the run is still as `rec` ended. Answers the record as it then stands. One whose
    /// round could not be queued goes to Jeremy (`needs_you`, with why), never left reported with
    /// nothing coming.
    fn queue_handoff(&self, rec: RunRecord, why: &str, checkpoint: Option<&str>) -> RunRecord {
        let base = rec.default_branch.clone().unwrap_or_else(|| "main".into());
        let saved = checkpoint.filter(|_| rec.is_cloud()).map(|sha| {
            (
                format!("jesse/{}-wip", crate::devjob::cloud::record_slug(&rec)),
                sha,
            )
        });
        let text = land::handoff_text(
            why,
            &base,
            saved.as_ref().map(|(branch, sha)| (branch.as_str(), *sha)),
        );
        let prepared = self.prepare_round(&rec);
        let _gate = lock(&self.gate);
        let dir = self.settings.run_dir(&rec.run_id);
        let Ok(cur) = read_run(&dir) else {
            return rec;
        };
        // A reply, a close or anything else since the end wins.
        if cur.rounds.len() != rec.rounds.len() || cur.status != rec.status {
            return cur;
        }
        let queued = prepared.and_then(|note| {
            self.queue_round_prepared(&cur, &text, Some(land::AUTO_HANDOFF), note, |_, _| {})
        });
        match queued {
            Ok(r) => {
                eprintln!(
                    "jesse-bridge: hostrun {} {}",
                    r.run_id,
                    land::handoff_line(why)
                );
                r
            }
            Err(e) => {
                let line = land::handoff_failed_line(why, e.message());
                eprintln!("jesse-bridge: hostrun {}: {line}", rec.run_id);
                let url = cur.open_pull().map(str::to_string);
                update_run(&dir, |x| {
                    x.status = RunStatus::NeedsYou;
                    x.note_attention(now_ms(), &line, url.clone());
                })
                .unwrap_or(cur)
            }
        }
    }

    /// The one push for a land round that handed off (DJ76): sent when `rec`'s current round is
    /// the normal round just queued for it and nothing has started it yet.
    pub async fn push_handoff(&self, rec: &RunRecord) {
        let Some(line) = land::fresh_handoff(rec) else {
            return;
        };
        self.send_effects(vec![Effect::Push {
            title: format!("Run {} handed off", rec.run_id),
            body: line,
            run_id: rec.run_id.clone(),
        }])
        .await;
    }

    /// The Job a cloud slot took for `run_id` is made: when the slot fixed the run's author as
    /// Codex or Kimi, the "Run started on Codex" (or Kimi) push, read as a Studio run's is
    /// (DJ45). Nothing for a Claude or Gemini run, or a run that pushed already.
    pub async fn cloud_job_started(self: &Arc<Self>, run_id: &str) {
        let Some(why) = lock(&self.cloud_overflow).started.remove(run_id) else {
            return;
        };
        let Some(rec) = self.get(run_id) else {
            return;
        };
        if rec.author() == author::Author::Claude {
            return;
        }
        self.send_effects(vec![Effect::Push {
            title: format!("Run started on {}", rec.author().label()),
            body: started_on_body(&rec, why.as_deref()),
            run_id: rec.run_id.clone(),
        }])
        .await;
    }

    /// The cloud's watcher saw the Job `job` of run `run_id` running on a worker (its pod
    /// running, or its agent container started in a pod that has since ended): the run has
    /// started, and its start turn goes now if it is still due (DJ58). Reads only that run's
    /// record. A later round's Job, a Job seen again and a Job that is not the run's current one
    /// send nothing.
    pub async fn cloud_job_running(self: &Arc<Self>, run_id: &str, job: &str) {
        if !valid_run_id(run_id) {
            return;
        }
        let dir = self.settings.run_dir(run_id);
        let due = |r: &RunRecord| {
            r.status == RunStatus::Running
                && r.start_turn == Some(StartTurn::Due)
                && r.cloud.as_ref().and_then(|c| c.job_name.as_deref()) == Some(job)
        };
        if !read_run(&dir).is_ok_and(|r| due(&r)) {
            return;
        }
        let text = tokio::task::spawn_blocking(move || claim_start_turn(&dir))
            .await
            .ok()
            .flatten();
        if let Some(text) = text {
            self.send_start_turn(run_id, text).await;
        }
    }

    /// Whether author `a` may overflow in the cloud at `now`: not out of use for a failed
    /// cloud credential ([`HostRuns::cloud_credential_failed`]).
    pub fn cloud_agent_available(&self, a: author::Author, now: u64) -> bool {
        self.cloud_agent_available_in(a, now, crate::devjob::cloud::MAIN_POOL)
    }

    /// [`HostRuns::cloud_agent_available`] on pool `pool` (DJ55): each pool's Secret is its own,
    /// so a credential that failed on one pool says nothing of another's.
    pub fn cloud_agent_available_in(&self, a: author::Author, now: u64, pool: &str) -> bool {
        let retry_ms = lock(&self.cloud_overflow).retry_ms;
        cloud_down_until(&self.runs(), a, retry_ms, pool).is_none_or(|until| until <= now)
    }

    /// The Job `job`'s agent `a` reported `failure_kind: credential` (DJ45): its cloud credential
    /// is absent, or the provider refused it. A Codex or Kimi agent is out of use for overflow
    /// in the cloud for `[devjob.cloud] credential_retry_minutes`, then tried again. When the
    /// run that owns the Job overflowed to `a` and this was its first Job, it never started: it
    /// goes back to the queue, its author unfixed, for the next overflow agent or to wait, and
    /// the Job is set aside as `limit_refused` Jobs are (`credential_refused`). Any other run
    /// (asked for `a` by name, or further along) ends as its report says. `Ok(None)` when no
    /// running run has `job` as its Job, or `a` is Claude; `Err` when the record could not be
    /// written.
    pub fn cloud_credential_failed(
        &self,
        job: &str,
        a: author::Author,
        now: u64,
    ) -> Result<Option<CredentialFailed>, String> {
        if a == author::Author::Claude {
            return Ok(None);
        }
        let _gate = lock(&self.gate);
        let runs = self.runs();
        let Some((dir, rec)) = runs.iter().find(|(_, r)| r.owns_job(job)).cloned() else {
            return Ok(None);
        };
        let retry_ms = lock(&self.cloud_overflow).retry_ms;
        let pool = rec
            .cloud_pool()
            .unwrap_or(crate::devjob::cloud::MAIN_POOL)
            .to_string();
        // A Job already set aside for its credential (a pass that stopped before marking it
        // reported): set aside again, nothing recorded or pushed twice.
        if rec
            .cloud
            .as_ref()
            .is_some_and(|c| c.credential_refused.iter().any(|j| j == job))
        {
            return Ok(Some(CredentialFailed {
                until_ms: cloud_down_until(&runs, a, retry_ms, &pool).unwrap_or(now),
                record: rec,
                requeued: true,
                first: false,
                pool,
            }));
        }
        if rec.status != RunStatus::Running
            || rec.cloud.as_ref().and_then(|c| c.job_name.as_deref()) != Some(job)
        {
            return Ok(None);
        }
        // Only the run's own author's credential: a report naming another agent puts nobody
        // out of use.
        if rec.fixed_author() != Some(a) {
            eprintln!(
                "jesse-bridge: hostrun {}: its Job {job} reported a {} credential failure, but \
                 its author is not {}; ignored",
                rec.run_id,
                a.label(),
                a.label()
            );
            return Ok(None);
        }
        let until = now.saturating_add(retry_ms);
        let first = cloud_down_until(&runs, a, retry_ms, &pool).is_none_or(|u| u <= now);
        let requeue = rec.author == Some(a)
            && rec.overflow.is_some()
            && rec.rounds.len() == 1
            && rec
                .cloud
                .as_ref()
                .is_some_and(|c| c.jobs.iter().all(|j| j == job));
        let at = rfc(now);
        let failure = CredentialFailure {
            agent: a,
            at: at.clone(),
            pool: stored_pool(&pool),
        };
        let record = if requeue {
            update_run(&dir, |x| {
                x.status = RunStatus::Queued;
                x.waiting_for = Some(WAITING_CLOUD.to_string());
                x.started_at = None;
                x.stalled_since = None;
                x.resume_at = None;
                x.author = None;
                x.author_launch = None;
                x.overflow = None;
                if let Some(cur) = x.round_mut() {
                    cur.finished_at = Some(at.clone());
                    cur.outcome = Some(RunStatus::Held);
                    // Its author is picked again when it is taken again.
                    cur.author = None;
                    cur.author_reason = None;
                }
                let before = x
                    .cloud
                    .as_mut()
                    .and_then(|c| c.reviewers_before_author.take());
                if let Some(snapshot) = before {
                    snapshot.restore(x);
                }
                if let Some(c) = x.cloud.as_mut() {
                    c.job_name = None;
                    c.jobs.retain(|j| j != job);
                    c.taken_at = None;
                    if !c.credential_refused.iter().any(|j| j == job) {
                        c.credential_refused.push(job.to_string());
                    }
                    c.credential_failures.push(failure.clone());
                }
            })
            .map_err(|e| format!("{}: could not be queued again: {e}", rec.run_id))?
        } else {
            update_run(&dir, |x| {
                if let Some(c) = x.cloud.as_mut() {
                    c.credential_failures.push(failure.clone());
                }
            })
            .map_err(|e| format!("{}: the failure could not be recorded: {e}", rec.run_id))?
        };
        eprintln!(
            "jesse-bridge: hostrun {}: its Job {job}'s {} credential failed in the cloud; {} \
             is passed over until {}{}",
            rec.run_id,
            a.label(),
            a.label(),
            rfc(until),
            if requeue { "; QUEUED again" } else { "" }
        );
        Ok(Some(CredentialFailed {
            record,
            requeued: requeue,
            first,
            until_ms: until,
            pool,
        }))
    }

    /// [`HostRuns::cloud_credential_failed`], then one push when the agent was in use until now:
    /// which agent and which Secret keys, and until when no cloud run overflows to it.
    pub async fn cloud_credential_failed_and_push(
        self: &Arc<Self>,
        job: &str,
        a: author::Author,
        now: u64,
    ) -> Result<Option<CredentialFailed>, String> {
        let this = self.clone();
        let j = job.to_string();
        let out = tokio::task::spawn_blocking(move || this.cloud_credential_failed(&j, a, now))
            .await
            .map_err(|e| format!("the credential task failed: {e}"))??;
        let Some(out) = out else {
            return Ok(None);
        };
        if out.first {
            self.send_effects(vec![Effect::Push {
                title: format!("Cloud {} credential failed", a.label()),
                body: cloud_credential_body_in(
                    a,
                    job,
                    out.until_ms,
                    now,
                    &self.cloud_pools(),
                    &out.pool,
                ),
                run_id: out.record.run_id.clone(),
            }])
            .await;
        }
        self.wake();
        if let Some(c) = self.cloud_jobs.get() {
            c.wake();
        }
        Ok(Some(out))
    }

    /// The cloud account's usage limit refused the agent of the Job `job` ([`CloudLimit`]): the
    /// run that owns it is held, never failed. Its round ends with outcome `held` and no report;
    /// the run goes back to waiting for a cloud slot (`queued`, `waiting_for`
    /// [`WAITING_CLOUD_LIMIT`], `resume_at` the reset, else an hour from `now`) with its branch,
    /// its checkpoint, its prompt and its place in the queue as they were; the refused Job is
    /// set aside from `jobs`, so the next is the Job a fresh launch would make. Every run
    /// already held waits for the same reset: the probe's new reset when it is the probe that
    /// was refused again, else the later of the two. `Ok(None)` when no running run has `job`
    /// as its Job (a retried pass, or a Job no record owns); `Err` when the run's record could
    /// not be written, so the caller leaves the Job unreported and the next pass tries again.
    pub fn cloud_held(
        &self,
        job: &str,
        resets_at_ms: Option<u64>,
        now: u64,
    ) -> Result<Option<CloudHeld>, String> {
        let _gate = lock(&self.gate);
        let runs = self.runs();
        let Some((dir, rec)) = runs.iter().find(|(_, r)| r.owns_job(job)).cloned() else {
            return Ok(None);
        };
        if rec.status != RunStatus::Running
            || rec.cloud.as_ref().and_then(|c| c.job_name.as_deref()) != Some(job)
        {
            return Ok(None);
        }
        // Only the pool whose account refused it is held (DJ55).
        let pool = rec
            .cloud_pool()
            .unwrap_or(crate::devjob::cloud::MAIN_POOL)
            .to_string();
        let others: Vec<&(PathBuf, RunRecord)> = runs
            .iter()
            .filter(|(_, r)| r.run_id != rec.run_id && r.holds_pool(&pool))
            .collect();
        let probe = rec.cloud_limit().is_some_and(|l| l.probe);
        let own = resets_at_ms
            .filter(|&t| t > now)
            .unwrap_or(now.saturating_add(LIMIT_RETRY_MS));
        let current = others
            .iter()
            .filter(|(_, r)| r.status == RunStatus::Queued)
            .filter_map(|(_, r)| ms_opt(&r.resume_at))
            .max();
        let until = match current {
            Some(c) if !probe => c.max(own),
            _ => own,
        };
        let first = others.is_empty() && rec.cloud_limit().is_none();
        let (at, resume) = (rfc(now), rfc(until));
        let record = update_run(&dir, |x| {
            x.status = RunStatus::Queued;
            x.waiting_for = Some(WAITING_CLOUD_LIMIT.to_string());
            x.resume_at = Some(resume.clone());
            x.started_at = None;
            x.stalled_since = None;
            if let Some(cur) = x.round_mut() {
                cur.finished_at = Some(at.clone());
                cur.outcome = Some(RunStatus::Held);
            }
            if let Some(c) = x.cloud.as_mut() {
                c.job_name = None;
                c.jobs.retain(|j| j != job);
                if !c.limit_refused.iter().any(|j| j == job) {
                    c.limit_refused.push(job.to_string());
                }
                let since = c
                    .limit
                    .as_ref()
                    .map_or_else(|| at.clone(), |l| l.since.clone());
                c.limit = Some(CloudLimit {
                    since,
                    pool: stored_pool(&pool),
                    ..CloudLimit::default()
                });
            }
        })
        .map_err(|e| format!("{}: the hold could not be recorded: {e}", rec.run_id))?;
        for (d, r) in &others {
            if r.status == RunStatus::Queued && r.resume_at.as_deref() != Some(resume.as_str()) {
                let _ = update_run(d, |x| {
                    if x.status == RunStatus::Queued && x.cloud_limit().is_some() {
                        x.resume_at = Some(resume.clone());
                    }
                });
            }
        }
        eprintln!(
            "jesse-bridge: hostrun {}: its Job {job} was refused by {} usage limit; HELD \
             until {resume}{}",
            rec.run_id,
            if pool == crate::devjob::cloud::MAIN_POOL {
                "the cloud's".to_string()
            } else {
                format!("pool {pool}'s")
            },
            if probe {
                " (the probe, refused again)"
            } else {
                ""
            }
        );
        Ok(Some(CloudHeld {
            record,
            first,
            held: others.len() + 1,
            until_ms: until,
            pool,
        }))
    }

    /// The Job `job` struck a newly promoted dev-agent image (DJ61): its run goes back to the
    /// queue as a held run does, unreported and not charged a round (its round ends `held` and
    /// is tried again), with its branch, its checkpoint and its place in the queue as they
    /// were; the struck Job is set aside from `jobs`, so the next is the Job a fresh launch of
    /// the round would make, on whatever image the channel then chooses. `Ok(None)` when no
    /// running run has `job` as its Job; `Err` when the record could not be written.
    pub fn cloud_image_struck(
        &self,
        job: &str,
        why: &str,
        now: u64,
    ) -> Result<Option<RunRecord>, String> {
        let _gate = lock(&self.gate);
        let runs = self.runs();
        let Some((dir, rec)) = runs.iter().find(|(_, r)| r.owns_job(job)).cloned() else {
            return Ok(None);
        };
        if rec
            .cloud
            .as_ref()
            .is_some_and(|c| c.image_struck.iter().any(|j| j == job))
        {
            return Ok(Some(rec));
        }
        if rec.status != RunStatus::Running
            || rec.cloud.as_ref().and_then(|c| c.job_name.as_deref()) != Some(job)
        {
            return Ok(None);
        }
        let at = rfc(now);
        let record = update_run(&dir, |x| {
            x.status = RunStatus::Queued;
            x.waiting_for = Some(WAITING_CLOUD.to_string());
            x.started_at = None;
            x.stalled_since = None;
            x.error = Some(format!(
                "its Job {job} struck the dev-agent image: {why}; queued again"
            ));
            if let Some(cur) = x.round_mut() {
                cur.finished_at = Some(at.clone());
                cur.outcome = Some(RunStatus::Held);
            }
            if let Some(c) = x.cloud.as_mut() {
                c.job_name = None;
                c.jobs.retain(|j| j != job);
                c.image_struck.push(job.to_string());
            }
        })
        .map_err(|e| format!("{}: could not be queued again: {e}", rec.run_id))?;
        eprintln!(
            "jesse-bridge: hostrun {}: its Job {job} struck the dev-agent image ({why}); QUEUED \
             again",
            rec.run_id
        );
        self.wake();
        Ok(Some(record))
    }

    /// While no pool has a dev-agent image yet (the first smoke, DJ61), each queued run only
    /// the cloud may start says it waits for that smoke ([`WAITING_IMAGE_SMOKE`]); once one
    /// passes (`on` false), it waits for a cloud slot again.
    pub fn cloud_image_wait(&self, on: bool) {
        // With an image in hand, nothing changes from one pass to the next: the runs were
        // moved back once, when it came, and new ones queue as waiting for the cloud.
        if !on && lock(&self.image_wait).replace(on) == Some(false) {
            return;
        }
        *lock(&self.image_wait) = Some(on);
        let _gate = lock(&self.gate);
        for (dir, r) in self
            .runs()
            .iter()
            .filter(|(_, r)| r.status == RunStatus::Queued && r.host == RunHost::Cloud)
        {
            let want = match (on, r.waiting_for.as_deref()) {
                (true, Some(WAITING_CLOUD)) => WAITING_IMAGE_SMOKE,
                (false, Some(WAITING_IMAGE_SMOKE)) => WAITING_CLOUD,
                _ => continue,
            };
            let _ = update_run(dir, |x| {
                if x.status == RunStatus::Queued {
                    x.waiting_for = Some(want.to_string());
                }
            });
        }
    }

    /// Note the model the run's Job `job` was given (DJ72), for `devjob_list` and
    /// `devjob_status`, while `job` is still its newest: a capped run's continuation, which the
    /// cloud makes itself and may build under a changed setting. `None` (a Codex or Kimi Job,
    /// or a Gemini Job with no model) clears an earlier Job's.
    pub fn note_job_model(&self, run_id: &str, job: &str, model: Option<&str>) {
        let _gate = lock(&self.gate);
        if let Err(e) = update_run(&self.settings.run_dir(run_id), |x| {
            if let Some(c) = x
                .cloud
                .as_mut()
                .filter(|c| c.job_name.as_deref() == Some(job))
            {
                c.job_model = model.map(str::to_string);
            }
        }) {
            eprintln!("jesse-bridge: hostrun {run_id}: {e}");
        }
    }

    /// The dev-agent image the run's Job `job` runs, its newest (DJ61).
    pub fn note_job_image(&self, run_id: &str, job: &str, image: &str) {
        let _gate = lock(&self.gate);
        if let Err(e) = update_run(&self.settings.run_dir(run_id), |x| {
            if let Some(c) = x.cloud.as_mut() {
                c.image = Some(image.to_string());
                c.job_images.insert(job.to_string(), image.to_string());
            }
        }) {
            eprintln!("jesse-bridge: hostrun {run_id}: {e}");
        }
    }

    /// [`HostRuns::cloud_held`], then the one "Cloud paused" push when the hold began with this
    /// run ([`cloud_paused_body`]). A run that joins a hold already on, or a probe refused
    /// again, pushes nothing.
    pub async fn cloud_held_and_push(
        self: &Arc<Self>,
        job: &str,
        resets_at_ms: Option<u64>,
        now: u64,
    ) -> Result<Option<CloudHeld>, String> {
        let this = self.clone();
        let j = job.to_string();
        let held = tokio::task::spawn_blocking(move || this.cloud_held(&j, resets_at_ms, now))
            .await
            .map_err(|e| format!("the hold task failed: {e}"))??;
        let Some(held) = held else {
            return Ok(None);
        };
        if held.first {
            self.send_effects(vec![Effect::Push {
                title: cloud_paused_title(&held.pool),
                body: cloud_paused_body(held.held, held.until_ms, now),
                run_id: held.record.run_id.clone(),
            }])
            .await;
        }
        self.wake();
        Ok(Some(held))
    }

    /// The hold's probes: `None` while the cloud's usage limit hold is off, else the Jobs of
    /// the runs out as its probe (none while it waits for the reset), and of the running runs
    /// that never wait on Claude (a Codex, Kimi or Gemini run, an overflow among them: DJ45).
    /// Only those Jobs may be released onto a worker while it is on; a Claude Job made before
    /// the refusal waits.
    pub fn cloud_hold_probes(&self) -> Option<HashSet<String>> {
        self.cloud_hold_probes_in(crate::devjob::cloud::MAIN_POOL)
    }

    /// Every held pool's probes together, for the watcher's log reads: `None` while no pool is
    /// held.
    pub fn cloud_hold_probes_any(&self) -> Option<HashSet<String>> {
        let runs = self.runs();
        let now = now_ms();
        self.cloud_pools()
            .iter()
            .any(|p| self.pool_held_in(&runs, &p.name, now))
            .then(|| probes_in(&runs))
    }

    /// [`HostRuns::cloud_hold_probes`] for pool `pool` (DJ55): `None` while its own hold is off.
    /// The set may name Jobs of other pools; a pool's caller looks up only its own.
    pub fn cloud_hold_probes_in(&self, pool: &str) -> Option<HashSet<String>> {
        let runs = self.runs();
        self.pool_held_in(&runs, pool, now_ms())
            .then(|| probes_in(&runs))
    }

    /// The cloud's watcher read the running Job `job`'s log at `now`: whether its agent has
    /// started (`agent_running`). When the Job is the hold's probe, the first such reading is
    /// kept, and one [`CLOUD_PROBE_PAST_MS`] later the probe has got past the limit: the hold
    /// lifts and every held run waits for a cloud slot as usual. Whether it lifted.
    pub fn cloud_probe_seen(&self, job: &str, agent_running: bool, now: u64) -> bool {
        if !agent_running {
            return false;
        }
        let _gate = lock(&self.gate);
        let runs = self.runs();
        let Some((dir, rec)) = runs.iter().find(|(_, r)| {
            r.status == RunStatus::Running
                && r.cloud.as_ref().and_then(|c| c.job_name.as_deref()) == Some(job)
                && r.cloud_limit().is_some_and(|l| l.probe)
        }) else {
            return false;
        };
        match rec.cloud_limit().and_then(|l| ms_opt(&l.agent_seen_at)) {
            None => {
                let _ = update_run(dir, |x| {
                    if let Some(l) = x.cloud.as_mut().and_then(|c| c.limit.as_mut()) {
                        l.agent_seen_at = Some(rfc(now));
                    }
                });
                false
            }
            Some(seen) if now >= seen.saturating_add(CLOUD_PROBE_PAST_MS) => {
                let pool = rec
                    .cloud_limit()
                    .map_or(crate::devjob::cloud::MAIN_POOL, |l| pool_name(&l.pool));
                self.lift_cloud_limit_locked(&rec.run_id, pool);
                true
            }
            Some(_) => false,
        }
    }

    /// Whether the cloud's usage limit hold is on: any run held, or out as its probe. Each
    /// queued run only the cloud may start says so (`waiting_for` [`WAITING_CLOUD_LIMIT`])
    /// while it is, and waits for a cloud slot again ([`WAITING_CLOUD`]) once it is not.
    pub fn cloud_hold_pass(&self) -> bool {
        let _gate = lock(&self.gate);
        let runs = self.runs();
        self.mark_waits(&runs, now_ms())
    }

    /// Each queued run only the cloud may start says whether it waits for a usage limit
    /// ([`mark_cloud_waits`]): a run pinned to a pool, for that pool's hold; any other, while
    /// every pool is held. Whether every pool is held.
    fn mark_waits(&self, runs: &[(PathBuf, RunRecord)], now: u64) -> bool {
        let every = self.all_pools_held(runs, now);
        // A run a `land_rounds_only` pool may not take (DJ74) waits for the limit once every
        // other pool is held.
        let pools = self.cloud_pools();
        let unreserved = pools
            .iter()
            .filter(|p| !p.land_rounds_only)
            .all(|p| self.pool_held_in(runs, &p.name, now));
        mark_cloud_waits(runs, |r| {
            match r.cloud.as_ref().and_then(|c| c.pinned_pool.as_deref()) {
                Some(p) => self.pool_held_in(runs, p, now),
                None if r.is_pull_round() => every,
                None => unreserved,
            }
        });
        every
    }

    /// A queued run pinned (`host: "cloud:<pool>"`) to a pool that is now `land_rounds_only`
    /// and that the pool may not take (DJ74): pinned before the key was set, it could never
    /// start. Its pin is dropped, so any other pool may take it, and the log says so. The
    /// caller holds the gate.
    fn unpin_from_reserved_locked(&self) {
        let reserved: Vec<String> = self
            .cloud_pools()
            .into_iter()
            .filter(|p| p.land_rounds_only)
            .map(|p| p.name)
            .collect();
        if reserved.is_empty() {
            return;
        }
        let pinned_there = |r: &RunRecord| {
            r.cloud
                .as_ref()
                .and_then(|c| c.pinned_pool.as_ref())
                .is_some_and(|p| reserved.contains(p))
        };
        for (dir, r) in self.runs() {
            if r.status != RunStatus::Queued || !pinned_there(&r) || r.is_pull_round() {
                continue;
            }
            let _ = update_run(&dir, |x| {
                if let Some(c) = x.cloud.as_mut() {
                    c.pinned_pool = None;
                }
            });
            eprintln!(
                "jesse-bridge: hostrun {}: its pool is land_rounds_only and may not take it; \
                 unpinned, any other cloud pool may take it",
                r.run_id
            );
        }
    }

    /// Whether every pool's usage limit hold is on: only then does a queued cloud run wait for
    /// the limit ([`WAITING_CLOUD_LIMIT`]) rather than for a slot. With one pool, its hold.
    fn all_pools_held(&self, runs: &[(PathBuf, RunRecord)], now: u64) -> bool {
        let pools = self.cloud_pools();
        pools.iter().all(|p| self.pool_held_in(runs, &p.name, now))
    }

    /// The hold is over (its probe got past the limit, `by`): every held run loses its hold and
    /// its `resume_at`, and every queued run only the cloud may start waits for a cloud slot as
    /// usual, under the usual slot and cost rules. The caller holds the gate.
    fn lift_cloud_limit_locked(&self, by: &str, pool: &str) {
        let runs = self.runs();
        let of_pool = |r: &RunRecord| r.cloud_limit().is_some_and(|l| pool_name(&l.pool) == pool);
        // The holds runs carried away from this pool are over too.
        for (dir, _) in runs
            .iter()
            .filter(|(_, r)| left_hold_until(r, pool).is_some())
        {
            let _ = update_run(dir, |x| {
                if let Some(c) = x.cloud.as_mut() {
                    c.left_holds.retain(|h| h.pool != pool);
                }
            });
        }
        // The held runs still queued start again: one "Runs resumed" push at the next pass.
        lock(&self.resumed).extend(
            runs.iter()
                .filter(|(_, r)| r.status == RunStatus::Queued && of_pool(r))
                .map(|(_, r)| r.run_id.clone()),
        );
        for (dir, r) in runs.iter().filter(|(_, r)| of_pool(r)) {
            let _ = update_run(dir, |x| {
                if let Some(c) = x.cloud.as_mut() {
                    c.limit = None;
                }
                if x.status == RunStatus::Queued {
                    x.resume_at = None;
                }
            });
            eprintln!(
                "jesse-bridge: hostrun {}: the cloud's usage limit hold is lifted",
                r.run_id
            );
        }
        let runs = self.runs();
        self.mark_waits(&runs, now_ms());
        if pool == crate::devjob::cloud::MAIN_POOL {
            eprintln!(
                "jesse-bridge: hostrun {by} got past the cloud's usage limit; the hold is lifted"
            );
        } else {
            eprintln!(
                "jesse-bridge: hostrun {by} got past pool {pool}'s usage limit; its hold is lifted"
            );
        }
        self.wake.notify_one();
        if let Some(c) = self.cloud_jobs.get() {
            c.wake();
        }
    }

    /// Who runs cloud Jobs for this bridge's cloud runs. Until it is attached a cloud run's
    /// Job cannot be cancelled from here.
    pub fn attach_cloud(&self, cloud: Arc<dyn CloudJobs>) {
        let _ = self.cloud_jobs.set(cloud);
    }

    /// The Job half of cancelling a cloud run [`HostRuns::cancel`] marked: a Job that never
    /// started is deleted and the run is cancelled now; a running one is ended through its
    /// deadline and reported by the cloud's watcher, which ends the run.
    async fn cancel_on_cloud(&self, rec: &RunRecord) -> Result<(), Refusal> {
        let Some(job) = rec.cloud.as_ref().and_then(|c| c.job_name.clone()) else {
            // Being taken: the taker sees the cancel when it names the Job.
            return Ok(());
        };
        let Some(cloud) = self.cloud_jobs.get().cloned() else {
            return Err(Refusal::Internal(
                "the cloud host ([devjob.cloud]) is not attached to this bridge".into(),
            ));
        };
        match cloud.cancel(&job).await.map_err(Refusal::Internal)? {
            CloudCancel::Stopping => Ok(()),
            CloudCancel::Deleted => {
                self.cloud_ended(&CloudEnd {
                    job,
                    status: RunStatus::Cancelled,
                    report_path: None,
                    continued_as: None,
                    error: None,
                    leaks: Vec::new(),
                    no_work: false,
                    pull_request: None,
                    wants_normal_round: None,
                    handoff_checkpoint: None,
                    blocked_main_red: None,
                });
                Ok(())
            }
        }
    }

    /// Cancel, then wake the watcher now and again once the grace has passed.
    pub async fn cancel_and_wake(self: &Arc<Self>, run_id: &str) -> Result<RunRecord, Refusal> {
        let this = self.clone();
        let id = run_id.to_string();
        let rec = tokio::task::spawn_blocking(move || this.cancel(&id))
            .await
            .map_err(|e| Refusal::Internal(format!("the cancel task failed: {e}")))??;
        if rec.on_cloud() && rec.status == RunStatus::Running {
            self.cancel_on_cloud(&rec).await?;
            self.wake();
            return Ok(self.get(run_id).unwrap_or(rec));
        }
        self.wake();
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(CANCEL_GRACE_MS + 1000)).await;
            this.wake();
        });
        Ok(rec)
    }

    /// Close a run Jeremy has settled: `needs_you`, `interrupted` or `failed` only; an
    /// `awaiting_merge` run is refused, naming its pull request ([`HostRuns::close_with`]).
    /// `reason` defaults to [`CLOSED_BY_JEREMY`]. Silent: no push and no turn.
    pub fn close(&self, run_id: &str, reason: Option<&str>) -> Result<RunRecord, Refusal> {
        self.close_with(run_id, reason, false)
    }

    /// [`HostRuns::close`]; with `force`, an `awaiting_merge` run too, whose merge is then no
    /// longer watched. Without it that run is refused with its pull request's URL, so a run
    /// still waiting on Jeremy's merge never leaves the list by accident.
    pub fn close_with(
        &self,
        run_id: &str,
        reason: Option<&str>,
        force: bool,
    ) -> Result<RunRecord, Refusal> {
        let reason = match reason.map(str::trim) {
            None | Some("") => CLOSED_BY_JEREMY.to_string(),
            Some(r) if r.len() > MAX_CLOSE_REASON_BYTES => {
                return Err(Refusal::Invalid(format!(
                    "the reason is {} bytes; the most is {MAX_CLOSE_REASON_BYTES}",
                    r.len()
                )))
            }
            Some(r) if r.contains(['\n', '\r']) => {
                return Err(Refusal::Invalid("the reason is one line".into()))
            }
            Some(r) => r.to_string(),
        };
        let may = |s: RunStatus| {
            matches!(
                s,
                RunStatus::NeedsYou | RunStatus::Interrupted | RunStatus::Failed
            ) || (force && s == RunStatus::AwaitingMerge)
        };
        let _gate = lock(&self.gate);
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))?;
        let refused = |r: &RunRecord| match (r.status, &r.merge_wait) {
            (RunStatus::AwaitingMerge, w) => Refusal::State(format!(
                "{run_id} is awaiting_merge: its pull request {} is still waiting on Jeremy's \
                 merge. Pass force: true (an archive: ?force=true) to close it anyway",
                w.as_ref()
                    .map(|w| w.url.as_str())
                    .unwrap_or("(no URL recorded)")
            )),
            (s, _) => Refusal::State(format!(
                "{run_id} is {}; only a needs_you, interrupted or failed run can be closed",
                s.label()
            )),
        };
        if !may(rec.status) {
            return Err(refused(&rec));
        }
        match close_run(&self.settings.run_dir(run_id), &reason, may, now_ms()) {
            Ok(Some(r)) => {
                self.drop_ready_reviews(&self.settings.run_dir(run_id));
                Ok(self.get(run_id).unwrap_or(r))
            }
            Ok(None) => Err(refused(&self.get(run_id).unwrap_or(rec))),
            Err(e) => Err(Refusal::Internal(e)),
        }
    }

    /// [`HostRuns::close_with`], off the async runtime.
    pub async fn close_blocking(
        self: &Arc<Self>,
        run_id: &str,
        reason: Option<String>,
        force: bool,
    ) -> Result<RunRecord, Refusal> {
        let this = self.clone();
        let id = run_id.to_string();
        tokio::task::spawn_blocking(move || this.close_with(&id, reason.as_deref(), force))
            .await
            .map_err(|e| Refusal::Internal(format!("the close task failed: {e}")))?
    }

    /// Change a queued run's priority (`devjob_priority`): the change is recorded in
    /// `priority_changes` with its time. Only a queued run (waiting for a slot, its repository,
    /// the disk or the limit) may change; any other is refused with its status. The same
    /// priority again changes nothing and records nothing.
    pub fn set_priority(&self, run_id: &str, priority: Priority) -> Result<RunRecord, Refusal> {
        let _gate = lock(&self.gate);
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))?;
        let refused = |s: RunStatus| {
            Refusal::State(format!(
                "{run_id} is {}; only a queued run's priority can be changed",
                s.label()
            ))
        };
        if rec.status != RunStatus::Queued {
            return Err(refused(rec.status));
        }
        if rec.priority == priority {
            return Ok(rec);
        }
        let now = rfc(now_ms());
        let mut status = RunStatus::Queued;
        let updated = update_run(&self.settings.run_dir(run_id), |r| {
            status = r.status;
            if r.status != RunStatus::Queued {
                return;
            }
            r.priority_changes.push(PriorityChange {
                at: now.clone(),
                from: r.priority,
                to: priority,
            });
            r.priority = priority;
        })
        .map_err(Refusal::Internal)?;
        if status != RunStatus::Queued {
            return Err(refused(status));
        }
        eprintln!(
            "jesse-bridge: hostrun PRIORITY {run_id} {} -> {}",
            rec.priority.label(),
            priority.label()
        );
        Ok(updated)
    }

    /// [`HostRuns::set_priority`], then one queue pass, so a run raised into a free slot starts
    /// now. Answers the record as the pass left it.
    pub async fn set_priority_and_pump(
        self: &Arc<Self>,
        run_id: &str,
        priority: Priority,
    ) -> Result<RunRecord, Refusal> {
        let this = self.clone();
        let id = run_id.to_string();
        let rec = tokio::task::spawn_blocking(move || this.set_priority(&id, priority))
            .await
            .map_err(|e| Refusal::Internal(format!("the priority task failed: {e}")))??;
        let effects = self.pump_blocking().await;
        self.send_effects(effects).await;
        self.wake();
        Ok(self.get(run_id).unwrap_or(rec))
    }

    fn item_settlement(&self, runs: &[(PathBuf, RunRecord)], i: usize) -> Option<String> {
        let step = runs[i].1.step()?;
        if item_ticked(&self.notes_root, step.0, step.1) == Some(true) {
            return Some(CLOSED_ITEM_TICKED.to_string());
        }
        runs[i + 1..]
            .iter()
            .rfind(|(_, n)| n.step() == Some(step))
            .map(|(_, n)| superseded_reason(&n.run_id))
    }

    /// The watcher's settling: close every `needs_you`, `interrupted` or `failed` run
    /// ([`settles_without_merge_wait`]) whose strand item's line is ticked
    /// ([`CLOSED_ITEM_TICKED`]), that a later run of the same item followed
    /// ([`superseded_reason`] of the newest such run, whatever its status), or whose reports
    /// have all moved to `Inbox/archive/` ([`CLOSED_REPORT_ARCHIVED`]). An `awaiting_merge` run
    /// is never closed here: only its merge watch or Jeremy settles it, since neither a ticked
    /// line, more work nor a filed report merges its pull request. Returns each run closed and
    /// why. Never touches a queued, running, paused or reviewing run.
    pub fn close_settled(&self, now: u64) -> Vec<(String, String)> {
        let _gate = lock(&self.gate);
        let mut out = Vec::new();
        // Oldest first (by `created_at`, then id), so a later run of an item is one further on.
        let runs = self.runs();
        for (i, (dir, r)) in runs.iter().enumerate() {
            if !settles_without_merge_wait(r.status) {
                continue;
            }
            let reason = if let Some(reason) = self.item_settlement(&runs, i) {
                reason
            } else if reports_archived(&self.notes_root, r) {
                CLOSED_REPORT_ARCHIVED.to_string()
            } else {
                continue;
            };
            match close_run(dir, &reason, settles_without_merge_wait, now) {
                Ok(Some(_)) => {
                    self.drop_ready_reviews(dir);
                    out.push((r.run_id.clone(), reason))
                }
                Ok(None) => {}
                Err(e) => eprintln!("jesse-bridge: hostrun {}: not closed: {e}", r.run_id),
            }
        }
        out
    }

    // ---- ARCHIVING ---------------------------------------------------------------------

    /// Take a run out of the runs list. Refuses a queued, running or paused run; closes a
    /// `needs_you` or `interrupted` run first ([`HostRuns::close`] with
    /// [`ARCHIVED_BY_JEREMY`]); refuses an `awaiting_merge` run, naming its pull request, as
    /// close does ([`HostRuns::archive_with`]); flags a `failed` one, like every other finished
    /// run, in place with its status kept. Idempotent: an archived run is answered as it is. A
    /// flag only: nothing of the run is moved or deleted. Silent: no push and no turn.
    pub fn archive(&self, run_id: &str) -> Result<RunRecord, Refusal> {
        self.archive_with(run_id, false)
    }

    /// [`HostRuns::archive`]; with `force`, an `awaiting_merge` run is closed first too
    /// ([`HostRuns::close_with`]).
    pub fn archive_with(&self, run_id: &str, force: bool) -> Result<RunRecord, Refusal> {
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))?;
        if rec.status.is_moving() {
            return Err(Refusal::State(format!(
                "{run_id} is {}; a queued, running or paused run cannot be archived",
                rec.status.label()
            )));
        }
        if rec.status.is_settleable() && !rec.status.is_archivable() {
            self.close_with(run_id, Some(ARCHIVED_BY_JEREMY), force)?;
        }
        lock(&self.unarchived).remove(run_id);
        let _gate = lock(&self.gate);
        match archive_run(
            &self.settings.run_dir(run_id),
            ARCHIVED_BY_JEREMY,
            RunStatus::is_archivable,
            now_ms(),
        ) {
            Ok(Ok(r)) => {
                self.drop_ready_reviews(&self.settings.run_dir(run_id));
                Ok(self.get(run_id).unwrap_or(r))
            }
            Ok(Err(s)) => Err(Refusal::State(format!(
                "{run_id} is {}; a queued, running or paused run cannot be archived",
                s.label()
            ))),
            Err(e) => Err(Refusal::Internal(e)),
        }
    }

    /// Put a run back in the runs list: clears `archived_at` and `archived_reason` and nothing
    /// else. Idempotent. The automatic archive leaves it alone until the bridge restarts.
    pub fn unarchive(&self, run_id: &str) -> Result<RunRecord, Refusal> {
        if self.get(run_id).is_none() {
            return Err(Refusal::NotFound(format!("no run {run_id:?}")));
        }
        let _gate = lock(&self.gate);
        lock(&self.unarchived).insert(run_id.to_string());
        update_run(&self.settings.run_dir(run_id), |r| {
            r.archived_at = None;
            r.archived_reason = None;
        })
        .map_err(Refusal::Internal)
    }

    /// [`HostRuns::archive_with`] (`force` as given) or [`HostRuns::unarchive`], off the
    /// async runtime.
    pub async fn archive_blocking(
        self: &Arc<Self>,
        run_id: &str,
        archived: bool,
        force: bool,
    ) -> Result<RunRecord, Refusal> {
        let this = self.clone();
        let id = run_id.to_string();
        tokio::task::spawn_blocking(move || {
            if archived {
                this.archive_with(&id, force)
            } else {
                this.unarchive(&id)
            }
        })
        .await
        .map_err(|e| Refusal::Internal(format!("the archive task failed: {e}")))?
    }

    /// Why the watcher would archive `r` now, if it would: its Drafts line is ticked, its
    /// reports have all moved to `Inbox/archive/`, or it finished more than
    /// [`AUTO_ARCHIVE_AFTER_DAYS`] ago. Never a run that is moving, waits on Jeremy, was cut
    /// off or failed, nor one already archived.
    pub fn auto_archive_reason(&self, r: &RunRecord, now: u64) -> Option<&'static str> {
        if r.archived_at.is_some() || !r.status.is_archivable() || r.status.needs_me() {
            return None;
        }
        if r.step()
            .and_then(|(slug, id)| item_ticked(&self.notes_root, slug, id))
            == Some(true)
        {
            return Some(ARCHIVED_ITEM_TICKED);
        }
        if reports_archived(&self.notes_root, r) {
            return Some(ARCHIVED_REPORT_ARCHIVED);
        }
        if r.attention.as_ref().is_some_and(|a| a.land_cap) {
            return None;
        }
        let age = now.saturating_sub(r.settled_at()?);
        (age > AUTO_ARCHIVE_AFTER_DAYS * DAY_MS).then_some(ARCHIVED_AGED)
    }

    /// The watcher's archiving, after [`HostRuns::close_settled`]: every run
    /// [`HostRuns::auto_archive_reason`] names, except those Jeremy unarchived since the bridge
    /// started. Silent. Returns each run archived and why.
    pub fn archive_settled(&self, now: u64) -> Vec<(String, String)> {
        let held = lock(&self.unarchived).clone();
        let _gate = lock(&self.gate);
        let mut out = Vec::new();
        for (dir, r) in self.runs() {
            if held.contains(&r.run_id) {
                continue;
            }
            let Some(reason) = self.auto_archive_reason(&r, now) else {
                continue;
            };
            let may = |s: RunStatus| s.is_archivable() && !s.needs_me();
            match archive_run(&dir, reason, may, now) {
                Ok(Ok(_)) => {
                    self.drop_ready_reviews(&dir);
                    eprintln!("jesse-bridge: hostrun {}: archived ({reason})", r.run_id);
                    out.push((r.run_id.clone(), reason.to_string()))
                }
                Ok(Err(_)) => {}
                Err(e) => eprintln!("jesse-bridge: hostrun {}: not archived: {e}", r.run_id),
            }
        }
        out
    }

    // ---- REVIEWS -----------------------------------------------------------------------

    /// A reviewed run's implementing round reported or waits for a merge (`outcome`): the round
    /// is recorded as finished, with no report written and nothing sent, and the run goes
    /// `reviewing` with its one review cycle: one review per reviewer, tagged `A`, `B`, … when
    /// there are several. Only the round that answers the review may wait for a merge.
    async fn begin_start_review(
        &self,
        dir: &Path,
        exit: &ExitInfo,
        outcome: RunStatus,
    ) -> Result<(), String> {
        let at = exit.ended_at.clone();
        let (code, signal) = (exit.code, exit.signal);
        let now = rfc(now_ms());
        // The reviewers are picked now, against the author of the round that made the head.
        let subs = self.stand_down_for_head(&read_run(dir)?, || self.studio_claude_held(now_ms()));
        let rec = update_run(dir, |r| {
            if r.reviews.iter().any(|v| v.origin == review::ORIGIN_START) {
                return;
            }
            apply_stand_down(r, &subs);
            r.open_start_review(&at, code, signal, outcome, &now);
        })?;
        eprintln!(
            "jesse-bridge: hostrun {} round {} REVIEWING (reviewers {})",
            rec.run_id,
            rec.rounds.len(),
            rec.reviewer_ids().join(", ")
        );
        if rec.author() == author::Author::Claude {
            self.lift_limit(now_ms());
        }
        self.wake();
        Ok(())
    }

    /// Give every `reviewing` run a review task, unless this process already runs one for it.
    pub fn start_reviews(self: &Arc<Self>) {
        let paced = self.pace_hold_now(PaceAccount::Studio, now_ms()).is_some();
        for (_, r) in self.runs() {
            if !Self::drives_review(&r) {
                continue;
            }
            // A Claude review on the Studio's account is a start pacing holds; it waits in
            // `reviewing` for the reset. A review already running is never stopped.
            if paced && self.review_waits_on_studio(&r) {
                continue;
            }
            if !lock(&self.reviewing).insert(r.run_id.clone()) {
                continue;
            }
            let this = self.clone();
            let id = r.run_id.clone();
            tokio::spawn(async move {
                this.drive_review(&id).await;
                lock(&this.reviewing).remove(&id);
                this.wake();
            });
        }
    }

    /// Wait (at most about ten seconds) until no review task runs in this process.
    pub async fn reviews_settled(&self) {
        for _ in 0..2000 {
            if lock(&self.reviewing).is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Whether a review task drives `rec` now: it is `reviewing`, or it asked a question and its
    /// start review runs meanwhile ([`RunRecord::starts_review`]).
    fn drives_review(rec: &RunRecord) -> bool {
        rec.status == RunStatus::Reviewing
            || (rec.status == RunStatus::NeedsYou
                && (rec.reviews.iter().any(|v| {
                    v.origin == review::ORIGIN_START && v.status == ReviewStatus::Running
                }) || rec
                    .open_start_cycle()
                    .is_some_and(|c| rec.start_retry_pending(c))))
    }

    /// One review cycle, start to hand off: every reviewer of the cycle whose note is not yet
    /// written runs at once, each in its own worktree and each ended by the hang catcher at
    /// [`review::REVIEW_HANG_SECS`]; once all have answered or failed, their findings are
    /// recorded. A start review that failed is retried once, at once, by a fallback
    /// ([`HostRuns::retry_failed_start_reviews`]). Then a start cycle with findings is handed off
    /// in one round, with Jeremy's held reply first, unless the run waits on Jeremy (its
    /// findings then wait for his reply); a start cycle none of whose reviews ran asks Jeremy
    /// and runs nothing ([`HostRuns::block_review`]). A review asked for after the fact is
    /// handed off, or the run is put back, as before.
    async fn drive_review(self: &Arc<Self>, run_id: &str) {
        let dir = self.settings.run_dir(run_id);
        let cycle = loop {
            let Ok(rec) = read_run(&dir) else {
                return;
            };
            if !Self::drives_review(&rec) {
                return;
            }
            let Some(cycle) = rec
                .reviews
                .iter()
                .rfind(|v| matches!(v.status, ReviewStatus::Running | ReviewStatus::Ready))
                .map(Review::cycle_of)
            else {
                // A start cycle none of whose reviews is open (the bridge stopped after a review
                // failed and before its retry, or before it asked Jeremy): its retry policy runs
                // now, then the cycle again, or Jeremy is asked. Never back to reported unreviewed.
                if let Some(c) = rec
                    .open_start_cycle()
                    .filter(|c| rec.status == RunStatus::Reviewing || rec.start_retry_pending(*c))
                {
                    if self.retry_failed_start_reviews_gated(&dir, c) {
                        continue;
                    }
                    break c;
                }
                // Reviewing with no open review cannot be left so: the run goes back to reported.
                let _ = update_run(&dir, |r| {
                    if r.status == RunStatus::Reviewing {
                        r.status = RunStatus::Reported;
                    }
                });
                return;
            };
            // The results are recorded and a start review that failed is given its one retry,
            // by a fallback, in one step under the reply gate: then the cycle runs again, for
            // the retry alone.
            match self.run_cycle(run_id, &dir, rec, cycle).await {
                None => return,
                Some(true) => continue,
                Some(false) => break cycle,
            }
        };
        let Ok(rec) = read_run(&dir) else {
            return;
        };
        let members: Vec<Review> = rec
            .reviews
            .iter()
            .filter(|x| x.cycle_of() == cycle)
            .cloned()
            .collect();
        let Some(lead) = members.first().cloned() else {
            return;
        };
        let any_ready = members.iter().any(|x| x.status == ReviewStatus::Ready);
        if lead.origin == review::ORIGIN_START {
            if !any_ready {
                self.block_review(&dir, cycle, None).await;
                return;
            }
            if rec.status != RunStatus::Reviewing {
                // The run asked Jeremy a question: its findings wait for his reply.
                eprintln!(
                    "jesse-bridge: hostrun {run_id}: review {cycle} ready; its findings wait for \
                     Jeremy's reply"
                );
                return;
            }
            let this = self.clone();
            let id = run_id.to_string();
            let handed = tokio::task::spawn_blocking(move || this.hand_off(&id, cycle))
                .await
                .unwrap_or_else(|e| Err(Refusal::Internal(e.to_string())));
            match handed {
                Ok(_) => {
                    let effects = self.pump_blocking().await;
                    self.send_effects(effects).await;
                }
                Err(e) => {
                    eprintln!(
                        "jesse-bridge: hostrun {run_id}: the review's hand off failed: {}",
                        e.message()
                    );
                    let why = format!("its hand off could not be queued: {}", e.message());
                    self.block_review(&dir, cycle, Some(&why)).await;
                }
            }
            return;
        }
        if lead.auto_reply && any_ready {
            let this = self.clone();
            let id = run_id.to_string();
            let handed = tokio::task::spawn_blocking(move || this.hand_off(&id, cycle))
                .await
                .unwrap_or_else(|e| Err(Refusal::Internal(e.to_string())));
            match handed {
                Ok(_) => {
                    let effects = self.pump_blocking().await;
                    self.send_effects(effects).await;
                    return;
                }
                Err(e) => eprintln!(
                    "jesse-bridge: hostrun {run_id}: the review's hand off failed: {}",
                    e.message()
                ),
            }
        }
        // A review asked for after the fact that waits (or that failed, or whose hand off could
        // not be queued): the run goes back to where it was, and Jeremy is told once.
        let prior = lead.prior_status.unwrap_or(RunStatus::Reported);
        let _ = update_run(&dir, |r| {
            if r.status == RunStatus::Reviewing {
                r.status = prior;
            }
        });
        if let Some(n) = self.sink.get().and_then(|s| s.notifier.clone()) {
            let ready: Vec<&Review> = members
                .iter()
                .filter(|x| x.status == ReviewStatus::Ready)
                .collect();
            let (title, body) = if !ready.is_empty() {
                (
                    format!("Run {run_id} reviewed"),
                    format!(
                        "{} finding(s) from {}; devjob_review_reply hands them off",
                        ready.iter().map(|x| x.count()).sum::<usize>(),
                        ready
                            .iter()
                            .map(|x| x.reviewer_label.as_str())
                            .collect::<Vec<_>>()
                            .join(" + ")
                    ),
                )
            } else {
                (
                    format!("Run {run_id} review failed"),
                    members
                        .iter()
                        .filter_map(|x| x.error.clone())
                        .collect::<Vec<_>>()
                        .join("; ")
                        .chars()
                        .take(180)
                        .collect(),
                )
            };
            n.notify(title, body, run_id.to_string()).await;
        }
    }

    /// Run every review of `cycle` still running, at once, and record what each found or why
    /// it failed. A review not answered [`review::REVIEW_HANG_SECS`] after it was asked for
    /// (its `requested_at`, so a restart does not reset it), reading the range included, is
    /// ended (its reviewer process with it: the reviewer's child is killed when its future is
    /// dropped) and failed with [`review::HANG_ERROR`]. A reviewer that is the run's own author
    /// fails without running ([`HostRuns::author_conflict`]). The results are recorded and the
    /// failed start reviews given their retry ([`HostRuns::retry_failed_start_reviews`]) in one
    /// step under the gate, so a reply never sees a cycle between the two. `Some(true)` when a
    /// retry was added, `Some(false)` when the cycle is done, `None` when the run stopped being
    /// reviewed meanwhile (its findings are dropped) or could not be read.
    async fn run_cycle(
        self: &Arc<Self>,
        run_id: &str,
        dir: &Path,
        rec: RunRecord,
        cycle: u32,
    ) -> Option<bool> {
        // A default reviewer that went down since the start is replaced now, before anything
        // reads the range: the cycle is still the one cycle, with one hand off.
        let rec = self.substitute_down_defaults(dir, cycle).unwrap_or(rec);
        let running: Vec<Review> = rec
            .reviews
            .iter()
            .filter(|v| v.cycle_of() == cycle && v.status == ReviewStatus::Running)
            .cloned()
            .collect();
        if running.is_empty() {
            return Some(self.retry_failed_start_reviews_gated(dir, cycle));
        }
        // Each review's deadline, from when it was asked for: what is left of its hang limit.
        let started = tokio::time::Instant::now();
        let now = now_ms();
        let deadline = |v: &Review| {
            let asked = ms_of(&v.requested_at).unwrap_or(now).min(now);
            let left = (review::REVIEW_HANG_SECS * 1000).saturating_sub(now - asked);
            started + Duration::from_millis(left)
        };
        let hung = |this: &Arc<Self>, v: &Review| {
            eprintln!("{}", review::timed_out_line(&rec.run_id, v.n));
            let (root, repo) = (this.settings.root.clone(), rec.repo.clone());
            let rwt = dir.join(format!("{}{}", review::REVIEW_WORKTREE_PREFIX, v.n));
            tokio::task::spawn_blocking(move || git::remove_detached_worktree(&root, &repo, &rwt))
        };
        // One range for the whole cycle, read before any reviewer starts, so every reviewer
        // reads the same base and head whatever moves meanwhile. Then every reviewer at once:
        // one task each, all awaited before anything is recorded.
        let mut results: Vec<(u32, Result<ReviewDone, String>)> = Vec::new();
        let first_deadline = running.iter().map(deadline).min().unwrap_or(started);
        match tokio::time::timeout_at(first_deadline, self.cycle_range(dir, &rec)).await {
            Err(_) => {
                for v in &running {
                    let _ = hung(self, v).await;
                    results.push((v.n, Err(review::HANG_ERROR.to_string())));
                }
            }
            Ok(Err(e)) => {
                for v in &running {
                    results.push((v.n, Err(e.clone())));
                }
            }
            Ok(Ok(range)) => {
                let range = Arc::new(range);
                let tasks: Vec<_> = running
                    .iter()
                    .map(|v| {
                        let conflict = self.author_conflict(&rec, &v.reviewer);
                        let (this, dir, rec, v, range) = (
                            self.clone(),
                            dir.to_path_buf(),
                            rec.clone(),
                            v.clone(),
                            range.clone(),
                        );
                        let until = deadline(&v);
                        tokio::spawn(async move {
                            if let Some(e) = conflict {
                                return Err(e);
                            }
                            match tokio::time::timeout_at(
                                until,
                                this.perform_review(&dir, &rec, &v, range),
                            )
                            .await
                            {
                                Ok(done) => done,
                                Err(_) => {
                                    eprintln!("{}", review::timed_out_line(&rec.run_id, v.n));
                                    let (root, repo) =
                                        (this.settings.root.clone(), rec.repo.clone());
                                    let rwt = dir.join(format!(
                                        "{}{}",
                                        review::REVIEW_WORKTREE_PREFIX,
                                        v.n
                                    ));
                                    let _ = tokio::task::spawn_blocking(move || {
                                        git::remove_detached_worktree(&root, &repo, &rwt)
                                    })
                                    .await;
                                    Err(review::HANG_ERROR.to_string())
                                }
                            }
                        })
                    })
                    .collect();
                for (v, t) in running.iter().zip(tasks) {
                    let res = t
                        .await
                        .unwrap_or_else(|e| Err(format!("the review task failed: {e}")));
                    results.push((v.n, res));
                }
            }
        }
        let now = rfc(now_ms());
        let mut applied = false;
        let retried = {
            let _gate = lock(&self.gate);
            let _ = update_run(dir, |r| {
                if !matches!(r.status, RunStatus::Reviewing | RunStatus::NeedsYou) {
                    return;
                }
                for (n, res) in &results {
                    let Some(x) = r.reviews.iter_mut().find(|x| x.n == *n) else {
                        continue;
                    };
                    if x.status != ReviewStatus::Running {
                        continue;
                    }
                    x.finished_at = Some(now.clone());
                    match res {
                        Ok(out) => {
                            x.status = ReviewStatus::Ready;
                            x.head = Some(out.head.clone());
                            x.base = Some(out.base.clone());
                            x.findings = out.findings.clone();
                            x.summary = Some(out.summary.clone());
                            x.angles = Some(out.angles.clone());
                            x.path = Some(out.path.clone());
                        }
                        Err(e) => {
                            x.status = ReviewStatus::Failed;
                            x.error = Some(review::one_line(e));
                        }
                    }
                    applied = true;
                }
            });
            applied && self.retry_failed_start_reviews(dir, cycle)
        };
        if !applied {
            // Cancelled while the reviewers worked: what they found goes nowhere.
            eprintln!("jesse-bridge: hostrun {run_id}: no longer reviewing; the review is dropped");
            for (_, res) in &results {
                if let Ok(out) = res {
                    archive_note(&self.notes_root, &out.path);
                }
            }
            return None;
        }
        for ((n, res), v) in results.iter().zip(&running) {
            match res {
                Ok(out) => eprintln!(
                    "jesse-bridge: hostrun {run_id} REVIEW {n} by {}: {} finding(s) at {}",
                    v.reviewer,
                    out.findings.len(),
                    out.path
                ),
                Err(e) => eprintln!("jesse-bridge: hostrun {run_id} REVIEW {n} FAILED: {e}"),
            }
        }
        Some(retried)
    }

    /// [`HostRuns::retry_failed_start_reviews`], taking the gate.
    fn retry_failed_start_reviews_gated(&self, dir: &Path, cycle: u32) -> bool {
        let _gate = lock(&self.gate);
        self.retry_failed_start_reviews(dir, cycle)
    }

    /// Every start review of `cycle` that failed and is not itself a fallback, and has not been
    /// retried, is retried once by the first of `[hostrun] fallback_reviewers` that can review
    /// and is not already in the cycle ([`review::pick_fallback`], as
    /// [`HostRuns::substitute_down_defaults`] picks): a new review in the same cycle and block,
    /// recorded as a substitution ([`review::Substitution::retry`]). One with no such fallback
    /// records why ([`Review::no_retry`]). Whether any retry was added. The caller holds the gate.
    fn retry_failed_start_reviews(&self, dir: &Path, cycle: u32) -> bool {
        let Ok(rec) = read_run(dir) else {
            return false;
        };
        let mut taken: Vec<String> = rec
            .reviews
            .iter()
            .filter(|v| v.cycle_of() == cycle)
            .map(|v| v.reviewer.clone())
            .collect();
        let mut plans: Vec<(u32, Result<ReviewerInfo, String>)> = Vec::new();
        for v in rec.reviews.iter().filter(|v| {
            v.cycle_of() == cycle
                && v.origin == review::ORIGIN_START
                && v.status == ReviewStatus::Failed
                && v.fallback_for.is_none()
                && v.retry_of.is_none()
                && v.retried_by.is_none()
                && v.no_retry.is_none()
        }) {
            if self.settings.fallback_reviewers.is_empty() {
                plans.push((v.n, Err("[hostrun] fallback_reviewers is empty".into())));
                continue;
            }
            match review::pick_fallback(
                &self.settings.fallback_reviewers,
                &taken,
                |id| self.check_reviewer_of(rec.author(), id),
                |i: &ReviewerInfo| i.id.as_str(),
            ) {
                Ok(info) => {
                    taken.push(info.id.clone());
                    plans.push((v.n, Ok(info)));
                }
                Err(tried) => plans.push((
                    v.n,
                    Err(tried
                        .iter()
                        .map(|(id, why)| {
                            format!("fallback {id} unavailable: {}", review::one_line(why))
                        })
                        .collect::<Vec<_>>()
                        .join("; ")),
                )),
            }
        }
        if plans.is_empty() {
            return false;
        }
        let now = rfc(now_ms());
        let mut added: Vec<(u32, u32, String)> = Vec::new();
        let _ = update_run(dir, |r| {
            if !matches!(r.status, RunStatus::Reviewing | RunStatus::NeedsYou) {
                return;
            }
            for (n, plan) in &plans {
                let Some(i) = r.reviews.iter().position(|x| x.n == *n) else {
                    continue;
                };
                match plan {
                    Ok(info) => {
                        let next = r.reviews.iter().map(|x| x.n).max().unwrap_or(0) + 1;
                        let failed = r.reviews[i].clone();
                        r.reviews[i].retried_by = Some(next);
                        r.reviews.push(Review {
                            n: next,
                            reviewer: info.id.clone(),
                            reviewer_label: info.label.clone(),
                            origin: review::ORIGIN_START.into(),
                            status: ReviewStatus::Running,
                            focus: failed.focus.clone(),
                            auto_reply: true,
                            requested_at: now.clone(),
                            cycle: Some(cycle),
                            tag: failed.tag.clone(),
                            fallback_for: Some(review::Substitution {
                                from: failed.reviewer.clone(),
                                to: info.id.clone(),
                                reason: failed
                                    .error
                                    .clone()
                                    .unwrap_or_else(|| "the review could not run".into()),
                                retry: true,
                            }),
                            retry_of: Some(failed.n),
                            ..Review::default()
                        });
                        added.push((failed.n, next, info.id.clone()));
                    }
                    Err(why) => r.reviews[i].no_retry = Some(why.clone()),
                }
            }
        });
        for (from, to, id) in &added {
            eprintln!(
                "jesse-bridge: hostrun {} review {from} failed; RETRY as review {to} by {id}",
                rec.run_id
            );
        }
        !added.is_empty()
    }

    /// Why a start cycle none of whose reviews ran could not run, on one line: each review
    /// tried, `<reviewer>: <error>`, and for one that could not be retried, `no retry: <why>`.
    /// Each part is shortened on its own ([`review::one_line`]) and the whole never is, so every
    /// reviewer tried is named however long one error is.
    fn blocked_reason(members: &[Review]) -> String {
        let mut out: Vec<String> = Vec::new();
        for v in members {
            if v.status == ReviewStatus::Failed {
                // A default that was down before its fallback stood in and failed: named too.
                if let Some(sub) = v.fallback_for.as_ref().filter(|s| !s.retry) {
                    out.push(format!(
                        "{}: default reviewer unavailable: {}",
                        sub.from,
                        review::one_line(&sub.reason)
                    ));
                }
                out.push(format!(
                    "{}: {}",
                    v.reviewer,
                    review::one_line(v.error.as_deref().unwrap_or("the review could not run"))
                ));
            }
            if let Some(why) = &v.no_retry {
                out.push(format!("no retry: {why}"));
            }
        }
        review::flat(&out.join("; "))
    }

    /// NO RUN FINISHES UNREVIEWED: the start review of `cycle` could not run, its one retry
    /// included (or its hand off could not be queued, `why`). Nothing is queued, marked ready or
    /// merged: the run goes `needs_you` with a report whose first line is
    /// [`review::BLOCKED_TEXT`], Jeremy is pushed as for any question, and his reply runs the
    /// review again ([`HostRuns::reply_to`]). The report is written beside the review notes,
    /// named by the cycle's first review's `path`, with the round's own report under it when that
    /// was never posted.
    async fn block_review(&self, dir: &Path, cycle: u32, why: Option<&str>) {
        let Ok(rec) = read_run(dir) else {
            return;
        };
        let run_id = rec.run_id.clone();
        let members: Vec<Review> = rec
            .reviews
            .iter()
            .filter(|x| x.cycle_of() == cycle)
            .cloned()
            .collect();
        let Some(lead) = members.first().cloned() else {
            return;
        };
        let reason = match why {
            Some(w) => w.to_string(),
            None => Self::blocked_reason(&members),
        };
        let line = review::blocked_line(&reason);
        let mut text = format!("{line}\n");
        if let Some(round) = rec.round() {
            match &round.report_path {
                None => {
                    let own = round_report(dir, round);
                    if !own.trim().is_empty() {
                        text.push('\n');
                        text.push_str(own.trim_end());
                        text.push('\n');
                    }
                }
                Some(p) => {
                    text.push('\n');
                    text.push_str(&format!(
                        "The round's report: [[{}]]\n",
                        p.strip_suffix(".md").unwrap_or(p)
                    ));
                }
            }
        }
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let rel = review::note_rel_path(&date, &run_id, lead.n);
        let body = format!(
            "---\nrun: {run_id}\nreview: {}\nrepo: {}\nbranch: {}\n---\n\n{text}",
            lead.n, rec.repo, rec.branch
        );
        let sink = self.sink.get().cloned();
        let now = rfc(now_ms());
        let mut moved = false;
        // Under the gate, and only while this cycle is still the run's open start cycle with
        // nothing of it running: a reply that came first (and ran the review again, or took the
        // findings) leaves it to that.
        let updated = {
            let _gate = lock(&self.gate);
            update_run(dir, |r| {
                if !matches!(r.status, RunStatus::Reviewing | RunStatus::NeedsYou)
                    || r.open_start_cycle() != Some(cycle)
                    || r.reviews.iter().any(|x| {
                        x.cycle_of() == cycle
                            && (x.status == ReviewStatus::Running
                                || (why.is_none() && x.status == ReviewStatus::Ready))
                    })
                {
                    return;
                }
                moved = true;
                r.status = RunStatus::NeedsYou;
                r.finished_at.get_or_insert_with(|| now.clone());
                if r.attention.is_none() {
                    r.note_attention(now_ms(), &line, None);
                }
                if let Some(x) = r.reviews.iter_mut().find(|x| x.n == lead.n) {
                    x.path = Some(rel.clone());
                }
                if let Some(cur) = r.round_mut() {
                    if cur.report_path.is_none() {
                        cur.report_path = Some(rel.clone());
                        cur.outcome = Some(RunStatus::NeedsYou);
                    }
                    cur.notified = true;
                }
            })
        };
        if !moved || updated.is_err() {
            return;
        }
        if let Some(sink) = &sink {
            if let Err(e) = write_report(&self.notes_root, &sink.broker, &run_id, &rel, &body).await
            {
                eprintln!("jesse-bridge: hostrun {run_id}: the blocked review's report: {e}");
            }
        }
        eprintln!("jesse-bridge: hostrun {run_id} REVIEW BLOCKED: {line}");
        if sink.is_some() {
            self.alert_now(now_ms()).await;
            if let Some(note) = &rec.strand {
                self.send_turn(report_turn_text(&run_id, note, &rel)).await;
            }
        }
    }

    /// Every review of `cycle` still to run whose reviewer came from `default_reviewers` and
    /// cannot review now is given the first fallback that can and is not already in the cycle,
    /// recorded on the review and the run. One with no such fallback fails here, naming every
    /// reviewer tried; with no fallbacks configured it is left to fail as it always has. A
    /// reviewer named by the start, the draft or the request is never replaced. `None` when
    /// nothing changed.
    fn substitute_down_defaults(&self, dir: &Path, cycle: u32) -> Option<RunRecord> {
        let rec = read_run(dir).ok()?;
        let eligible = |v: &Review| {
            v.cycle_of() == cycle
                && v.status == ReviewStatus::Running
                && v.fallback_for.is_none()
                && (v.by_default
                    || (v.origin == review::ORIGIN_START
                        && rec.source_of_reviewers() == review::SOURCE_DEFAULT))
        };
        let mut taken: Vec<String> = rec
            .reviews
            .iter()
            .filter(|v| v.cycle_of() == cycle)
            .map(|v| v.reviewer.clone())
            .collect();
        let mut changes: Vec<(u32, SubstituteOutcome)> = Vec::new();
        for v in rec.reviews.iter().filter(|v| eligible(v)) {
            let Err(reason) = self.check_reviewer(&v.reviewer) else {
                continue;
            };
            if self.settings.fallback_reviewers.is_empty() {
                continue;
            }
            match review::pick_fallback(
                &self.settings.fallback_reviewers,
                &taken,
                |id| self.check_reviewer_of(rec.author(), id),
                |i: &ReviewerInfo| i.id.as_str(),
            ) {
                Ok(info) => {
                    taken.push(info.id.clone());
                    let sub = review::Substitution {
                        from: v.reviewer.clone(),
                        to: info.id.clone(),
                        reason,
                        retry: false,
                    };
                    changes.push((v.n, Ok((sub, info.label))));
                }
                Err(tried) => {
                    changes.push((v.n, Err(review::with_fallbacks_tried(&reason, &tried))))
                }
            }
        }
        if changes.is_empty() {
            return None;
        }
        let now = rfc(now_ms());
        let updated = update_run(dir, |r| {
            for (n, change) in &changes {
                let Some(i) = r.reviews.iter().position(|x| x.n == *n) else {
                    continue;
                };
                if r.reviews[i].status != ReviewStatus::Running {
                    continue;
                }
                match change {
                    Ok((sub, label)) => {
                        let start = r.reviews[i].origin == review::ORIGIN_START;
                        let x = &mut r.reviews[i];
                        x.reviewer = sub.to.clone();
                        x.reviewer_label = label.clone();
                        x.fallback_for = Some(sub.clone());
                        x.by_default = true;
                        if start {
                            r.substitute_reviewer(sub, label);
                        } else {
                            r.substituted.push(sub.clone());
                        }
                    }
                    Err(why) => {
                        let x = &mut r.reviews[i];
                        x.status = ReviewStatus::Failed;
                        x.finished_at = Some(now.clone());
                        x.error = Some(format!(
                            "default reviewer {} unavailable: {why}",
                            x.reviewer
                        ));
                    }
                }
            }
        })
        .ok()?;
        for (n, change) in &changes {
            match change {
                Ok((sub, _)) => eprintln!(
                    "jesse-bridge: hostrun {} review {n}: fallback reviewer {}",
                    rec.run_id,
                    sub.line()
                ),
                Err(why) => eprintln!(
                    "jesse-bridge: hostrun {} review {n}: no fallback reviewer: {why}",
                    rec.run_id
                ),
            }
        }
        Some(updated)
    }

    /// The range a review cycle reads, once for every reviewer in it: the default branch
    /// fetched, the merge base and head of the run's work, and the diff between them. A Studio
    /// run's work is its worktree; a cloud run's is its pushed branch, fetched read only into the
    /// bridge's bare clone and read from a scratch checkout ([`REVIEW_RANGE_DIR`]) the bridge
    /// makes for this and removes at once.
    async fn cycle_range(&self, dir: &Path, rec: &RunRecord) -> Result<ReviewRange, String> {
        let worktree = dir.join(WORKTREE_DIR);
        let cloud = rec.on_cloud();
        if !cloud && !worktree.exists() {
            return Err("the run's worktree was removed, so there is nothing to read".into());
        }
        let (root, repo) = (self.settings.root.clone(), rec.repo.clone());
        let (url, branch) = (self.clone_url(&rec.repo), rec.branch.clone());
        let scratch = dir.join(REVIEW_RANGE_DIR);
        let base_sha = rec.base_sha.clone();
        let default_branch = rec.default_branch.clone();
        tokio::task::spawn_blocking(move || {
            let (main_ref, checkout) = if cloud {
                let (default, head) = git::fetch_branch_head(&root, &repo, &url, &branch)?;
                git::add_detached_worktree(&root, &repo, &scratch, &head)?;
                (format!("origin/{default}"), scratch.clone())
            } else if is_local_repo(&repo) {
                (git::LOCAL_DEFAULT_BRANCH.to_string(), worktree)
            } else {
                let bare = git::bare_path(&root, &repo);
                let fetched =
                    git::lock_repo(&root, &repo).and_then(|_lock| git::fetch_default(&bare));
                let main_ref = format!(
                    "origin/{}",
                    fetched.unwrap_or_else(|_| default_branch.unwrap_or_else(|| "main".into()))
                );
                (main_ref, worktree)
            };
            let range = review::review_range(&checkout, &main_ref, base_sha.as_deref()).and_then(
                |(base, head)| {
                    let diff = review::diff(&checkout, &base, &head)?;
                    Ok(ReviewRange { base, head, diff })
                },
            );
            if cloud {
                git::remove_detached_worktree(&root, &repo, &scratch);
            }
            range
        })
        .await
        .map_err(|e| format!("the review task failed: {e}"))?
    }

    /// The reviewer's part, on the cycle's one `range`: its own detached worktree at the head,
    /// the answer (retried once when the schema refuses it), the worktree checked untouched and
    /// removed, and the note written. Touches nothing of the run but its directory's
    /// `review-<n>*` files and the Inbox note.
    async fn perform_review(
        &self,
        dir: &Path,
        rec: &RunRecord,
        v: &Review,
        range: Arc<ReviewRange>,
    ) -> Result<ReviewDone, String> {
        let reviewer = self
            .reviewer
            .get()
            .cloned()
            .ok_or_else(|| "this bridge has no reviewer attached".to_string())?;
        let info = reviewer.check(&v.reviewer)?;
        let sink = self
            .sink
            .get()
            .cloned()
            .ok_or_else(|| "nothing is attached to write the note".to_string())?;
        let n = v.n;
        let review_wt = dir.join(format!("{}{n}", review::REVIEW_WORKTREE_PREFIX));
        let (root, repo) = (self.settings.root.clone(), rec.repo.clone());
        let (base, head, diff) = (range.base.clone(), range.head.clone(), range.diff.clone());
        let (rwt, h) = (review_wt.clone(), head.clone());
        tokio::task::spawn_blocking(move || git::add_detached_worktree(&root, &repo, &rwt, &h))
            .await
            .map_err(|e| format!("the review task failed: {e}"))??;
        let section = std::fs::read_to_string(dir.join(SECTION_MD))
            .or_else(|_| std::fs::read_to_string(dir.join(PROMPT_MD)))
            .unwrap_or_default();
        let prompt = review::reviewer_prompt(&section, v.focus.as_deref(), &base, &head, &diff);
        let timeout = Duration::from_secs(self.settings.review_timeout_minutes.saturating_mul(60));
        let ask = |prompt: String| {
            reviewer.review(ReviewCall {
                reviewer: info.id.clone(),
                prompt,
                cwd: review_wt.clone(),
                timeout,
            })
        };
        let answered: Result<review::ReviewOutput, String> = async {
            let first = ask(prompt.clone()).await?;
            let _ = write_atomic(&dir.join(review::answer_file(n, 1)), first.as_bytes());
            match review::parse_review(&first) {
                Ok(out) => Ok(out),
                Err(e1) => {
                    eprintln!("jesse-bridge: hostrun {} review {n}: the answer failed the schema ({e1}); retrying once", rec.run_id);
                    let second = ask(review::retry_prompt(&prompt, &first, &e1)).await?;
                    let _ = write_atomic(&dir.join(review::answer_file(n, 2)), second.as_bytes());
                    review::parse_review(&second).map_err(|e2| {
                        format!(
                            "the reviewer's answer failed the schema twice ({e2}); both answers are in the run directory ({} and {})",
                            review::answer_file(n, 1),
                            review::answer_file(n, 2)
                        )
                    })
                }
            }
        }
        .await;
        // The reviewer's worktree must be exactly as it was given: a change there is a write
        // the posture should have made impossible, and voids the review.
        let (root, repo, rwt, h) = (
            self.settings.root.clone(),
            rec.repo.clone(),
            review_wt.clone(),
            head.clone(),
        );
        let untouched = tokio::task::spawn_blocking(move || {
            let clean = review::worktree_untouched(&rwt, &h);
            git::remove_detached_worktree(&root, &repo, &rwt);
            clean
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = untouched {
            eprintln!(
                "jesse-bridge: WARNING: hostrun {} review {n}: the reviewer's worktree changed: {e}",
                rec.run_id
            );
            return Err(format!(
                "the reviewer's worktree changed ({e}); the review is void"
            ));
        }
        let out = answered?;
        let rel = v.path.clone().unwrap_or_else(|| {
            review::note_rel_path(
                &chrono::Local::now().format("%Y-%m-%d").to_string(),
                &rec.run_id,
                n,
            )
        });
        let noted = Review {
            reviewer: info.id.clone(),
            reviewer_label: info.label.clone(),
            head: Some(head.clone()),
            base: Some(base.clone()),
            findings: out.findings.clone(),
            summary: Some(out.summary.clone()),
            angles: Some(out.angles.clone()),
            ..v.clone()
        };
        let text = review::render_note(&rec.run_id, &rec.repo, &rec.branch, &noted);
        write_report(&self.notes_root, &sink.broker, &rec.run_id, &rel, &text).await?;
        Ok(ReviewDone {
            head,
            base,
            findings: out.findings,
            angles: out.angles,
            summary: out.summary,
            path: rel,
        })
    }

    /// The reviews of a cycle that could not run, and the default reviewers a reviewed run's
    /// own cycle went without: `<id>: <reason>` each.
    fn cycle_failures(rec: &RunRecord, members: &[Review]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if members
            .first()
            .is_some_and(|v| v.origin == review::ORIGIN_START)
        {
            out.extend(rec.reviewers_skipped.iter().map(|sk| {
                format!(
                    "{}: default reviewer unavailable: {}",
                    sk.reviewer,
                    review::one_line(&sk.reason)
                )
            }));
        }
        for v in members.iter().filter(|v| v.status == ReviewStatus::Failed) {
            // A failed review whose retry ran: the retry's fallback line says so instead.
            if let Some(m) = v.retried_by {
                if members
                    .iter()
                    .any(|x| x.n == m && x.status != ReviewStatus::Failed)
                {
                    continue;
                }
            }
            // A retry that failed too: the review it retried is named on its own.
            if let Some(sub) = v.fallback_for.as_ref().filter(|s| !s.retry) {
                out.push(format!(
                    "{}: default reviewer unavailable: {}",
                    sub.from,
                    review::one_line(&sub.reason)
                ));
            }
            out.push(format!(
                "{}: {}",
                v.reviewer,
                v.error.as_deref().unwrap_or("the review could not run")
            ));
        }
        out
    }

    /// The substitutions of the reviews of a cycle that ran.
    fn cycle_fallbacks(members: &[Review]) -> Vec<review::Substitution> {
        members
            .iter()
            .filter(|v| v.status != ReviewStatus::Failed)
            .filter_map(|v| v.fallback_for.clone())
            .collect()
    }

    /// Why a cycle none of whose reviews ran was handed off unreviewed (only a run recorded
    /// before DJ48, which handed such a cycle off; none is now): a lone review's own
    /// error, as 0.211.0 put it, else `<id>: <reason>` for each, joined with `; `.
    fn unreviewed_reason(rec: &RunRecord, members: &[Review]) -> String {
        match members {
            [one]
                if one.fallback_for.is_none()
                    && (rec.reviewers_skipped.is_empty() || one.origin != review::ORIGIN_START) =>
            {
                one.error
                    .clone()
                    .unwrap_or_else(|| "the review could not run".into())
            }
            _ => review::partly_reason(&Self::cycle_failures(rec, members)),
        }
    }

    /// What the hand off says for the review cycle `members` of `rec`: every finding of every
    /// review that ran, one block per reviewer when there are several, and what could not run.
    /// Only a cycle at least one of whose reviews ran is handed off ([`HostRuns::hand_off`]).
    /// A start review's hand off ends with the run's own merge decision, in plain words
    /// ([`review::handoff_finish`]); a cloud run's Job does its merging
    /// ([`review::HANDOFF_FINISH_CLOUD`]).
    fn handoff_text(rec: &RunRecord, members: &[Review]) -> String {
        let finish = members
            .first()
            .is_some_and(|v| v.origin == review::ORIGIN_START)
            .then(|| {
                if rec.on_cloud() {
                    review::HANDOFF_FINISH_CLOUD
                } else {
                    review::handoff_finish(rec.merges, is_local_repo(&rec.repo))
                }
            });
        let ran: Vec<&Review> = members
            .iter()
            .filter(|v| v.status != ReviewStatus::Failed)
            .collect();
        let blocks: Vec<review::Block> = ran
            .iter()
            .map(|v| review::Block {
                tag: v.tag.as_deref(),
                label: v.name(),
                id: &v.reviewer,
                findings: v.shown_findings(),
            })
            .collect();
        review::handoff_reply_cycle_with(
            &blocks,
            &Self::cycle_failures(rec, members),
            &Self::cycle_fallbacks(members),
            finish,
        )
    }

    /// Queue the hand off of review cycle `cycle`: the run's next round, in its own worktree
    /// and session, exactly as a reply would, with [`HostRuns::handoff_text`] as the message.
    /// One round for the whole cycle, however many reviewed.
    fn hand_off(&self, run_id: &str, cycle: u32) -> Result<RunRecord, Refusal> {
        let _gate = lock(&self.gate);
        self.hand_off_locked(run_id, cycle, None)
    }

    /// [`HostRuns::hand_off`], the gate held by the caller. Jeremy's reply goes first in the one
    /// round: the one held on the record ([`RunRecord::pending_reply`]), then `reply`, then
    /// the findings; the held one is cleared in the same write.
    fn hand_off_locked(
        &self,
        run_id: &str,
        cycle: u32,
        reply: Option<&str>,
    ) -> Result<RunRecord, Refusal> {
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))?;
        let members: Vec<Review> = rec
            .reviews
            .iter()
            .filter(|x| x.cycle_of() == cycle)
            .cloned()
            .collect();
        if members.is_empty() {
            return Err(Refusal::NotFound(format!("{run_id} has no review {cycle}")));
        }
        if members.iter().any(|v| v.answer_round.is_some()) {
            return Err(Refusal::State(format!(
                "{run_id}'s review {cycle} was already handed off"
            )));
        }
        // No run is handed off unreviewed: a cycle none of whose reviews ran asks Jeremy
        // instead ([`HostRuns::block_review`]).
        if !members.iter().any(|v| {
            matches!(
                v.status,
                ReviewStatus::Ready | ReviewStatus::HandedOff | ReviewStatus::Answered
            )
        }) {
            return Err(Refusal::State(format!(
                "{run_id}'s review {cycle} has no review that ran"
            )));
        }
        let mut text = String::new();
        for part in [rec.pending_reply.as_deref(), reply].into_iter().flatten() {
            text.push_str(part.trim_end());
            text.push_str("\n\n");
        }
        text.push_str(&Self::handoff_text(&rec, &members));
        self.queue_round_with(run_id, &text, Some(AUTO_REVIEW), |r, round| {
            r.pending_reply = None;
            for x in r.reviews.iter_mut().filter(|x| x.cycle_of() == cycle) {
                x.answer_round = Some(round);
                if x.status == ReviewStatus::Ready {
                    x.status = ReviewStatus::HandedOff;
                }
            }
        })
    }

    /// `devjob_review`: a review of a finished run, asked for after the fact, by one reviewer
    /// or several at once (one cycle, one hand off). Refuses a run that is queued, running,
    /// paused or already being reviewed, one with a review still waiting for its hand off, one
    /// with no commits beyond its base, `none`, more than [`review::MAX_REVIEWERS`] or a
    /// repeated one, and any reviewer the registry does not know or marks unhealthy. The run
    /// goes `reviewing`; the watcher runs it.
    pub fn request_review(
        &self,
        run_id: &str,
        reviewer: impl Into<review::ReviewerArg>,
        focus: Option<&str>,
        auto_reply: bool,
    ) -> Result<RunRecord, Refusal> {
        let arg: review::ReviewerArg = reviewer.into();
        // `None`: nothing named, so `default_reviewers` apply, each down one replaced by its
        // fallback, exactly as at a run's start.
        let ids = match review::choose(Some(&arg)).map_err(Refusal::Invalid)? {
            review::ReviewerChoice::Ids(ids) => Some(ids),
            review::ReviewerChoice::Unset if !self.settings.default_reviewers.is_empty() => None,
            review::ReviewerChoice::Unset | review::ReviewerChoice::Off => {
                return Err(Refusal::Invalid(
                    "a review needs a reviewer: name a model id".into(),
                ))
            }
        };
        let focus = review::checked_focus(focus).map_err(Refusal::Invalid)?;
        let _gate = lock(&self.gate);
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("{run_id:?} is not a Studio run")))?;
        match rec.status {
            RunStatus::Queued | RunStatus::Running | RunStatus::Paused => {
                return Err(Refusal::State(format!(
                    "{run_id} is still {}; a review reads a finished round",
                    rec.status.label()
                )))
            }
            RunStatus::Reviewing => {
                return Err(Refusal::State(format!(
                    "{run_id} is already being reviewed; one review at a time"
                )))
            }
            _ => {}
        }
        if let Some(w) = rec.reviews.iter().find(|v| v.status == ReviewStatus::Ready) {
            return Err(Refusal::State(format!(
                "{run_id}'s review {} is waiting for its hand off (devjob_review_reply); one \
                 review at a time",
                w.n
            )));
        }
        let mut infos: Vec<ReviewerInfo> = Vec::new();
        let mut subs: Vec<Option<review::Substitution>> = Vec::new();
        match &ids {
            Some(ids) => {
                for id in ids {
                    let info = self
                        .check_reviewer_of(rec.author(), id)
                        .map_err(Refusal::Invalid)?;
                    if infos.iter().any(|x| x.id == info.id) {
                        return Err(Refusal::Invalid(format!(
                            "reviewer {:?} is named twice",
                            info.id
                        )));
                    }
                    infos.push(info);
                    subs.push(None);
                }
            }
            None => {
                let d = self.resolve_defaults();
                if !d.skipped.is_empty() {
                    return Err(Refusal::Invalid(
                        d.skipped
                            .iter()
                            .map(review::Skipped::line)
                            .collect::<Vec<_>>()
                            .join("; "),
                    ));
                }
                for info in d.infos {
                    // A default that is the run's own author: Jeremy names another.
                    self.check_reviewer_of(rec.author(), &info.id)
                        .map_err(|e| Refusal::Invalid(format!("{e}; name a reviewer")))?;
                    subs.push(d.substituted.iter().find(|x| x.to == info.id).cloned());
                    infos.push(info);
                }
            }
        }
        let by_default = ids.is_none();
        let dir = self.settings.run_dir(run_id);
        let worktree = dir.join(WORKTREE_DIR);
        if !worktree.exists() {
            return Err(Refusal::State(format!(
                "{run_id}'s worktree was removed, so there is nothing to review"
            )));
        }
        // The commits beyond its base, from the clone's refs as they are: no fetch here.
        let main_ref = if is_local_repo(&rec.repo) {
            git::LOCAL_DEFAULT_BRANCH.to_string()
        } else {
            format!("origin/{}", rec.default_branch.as_deref().unwrap_or("main"))
        };
        review::review_range(&worktree, &main_ref, rec.base_sha.as_deref())
            .map_err(|e| Refusal::State(format!("{run_id}: {e}")))?;
        let now = rfc(now_ms());
        let many = infos.len() > 1;
        let updated = update_run(&dir, |r| {
            let first = r.reviews.len() as u32 + 1;
            let prior = r.status;
            for (i, info) in infos.iter().enumerate() {
                r.reviews.push(Review {
                    n: first + i as u32,
                    reviewer: info.id.clone(),
                    reviewer_label: info.label.clone(),
                    origin: review::ORIGIN_REQUEST.into(),
                    status: ReviewStatus::Running,
                    focus: focus.clone(),
                    auto_reply,
                    requested_at: now.clone(),
                    prior_status: Some(prior),
                    cycle: many.then_some(first),
                    tag: many.then(|| review::tag_for(i)),
                    by_default,
                    fallback_for: subs[i].clone(),
                    ..Review::default()
                });
            }
            r.substituted.extend(subs.iter().flatten().cloned());
            r.status = RunStatus::Reviewing;
        })
        .map_err(Refusal::Internal)?;
        eprintln!(
            "jesse-bridge: hostrun {run_id} REVIEW REQUESTED (reviewers {}, auto_reply {auto_reply})",
            infos.iter().map(|i| i.id.as_str()).collect::<Vec<_>>().join(", ")
        );
        Ok(updated)
    }

    /// [`HostRuns::request_review`], then the review task at once.
    pub async fn request_review_and_start(
        self: &Arc<Self>,
        run_id: &str,
        reviewer: impl Into<review::ReviewerArg>,
        focus: Option<String>,
        auto_reply: bool,
    ) -> Result<RunRecord, Refusal> {
        let this = self.clone();
        let (id, who) = (run_id.to_string(), reviewer.into());
        let rec = tokio::task::spawn_blocking(move || {
            this.request_review(&id, who, focus.as_deref(), auto_reply)
        })
        .await
        .map_err(|e| Refusal::Internal(format!("the review task failed: {e}")))??;
        // Pacing decides on the account's latest first: a Claude review is a start like any.
        let effects = self.pace_refresh(PaceAccount::Studio, now_ms()).await;
        self.send_effects(effects).await;
        self.start_reviews();
        Ok(rec)
    }

    /// `devjob_review_reply`: hand off the review that is waiting (`auto_reply` false), with
    /// the same fixed reply an automatic hand off sends.
    pub fn review_reply(&self, run_id: &str) -> Result<RunRecord, Refusal> {
        let rec = self
            .get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("{run_id:?} is not a Studio run")))?;
        if rec.status.is_moving() {
            return Err(Refusal::State(format!(
                "{run_id} is {}; the hand off waits until it has stopped",
                rec.status.label()
            )));
        }
        let Some(v) = rec
            .reviews
            .iter()
            .rfind(|v| v.status == ReviewStatus::Ready)
        else {
            return Err(Refusal::State(format!(
                "{run_id} has no review waiting for its hand off"
            )));
        };
        self.hand_off(run_id, v.cycle_of())
    }

    /// [`HostRuns::review_reply`], then start what the queue allows.
    pub async fn review_reply_and_pump(
        self: &Arc<Self>,
        run_id: &str,
    ) -> Result<RunRecord, Refusal> {
        let this = self.clone();
        let id = run_id.to_string();
        tokio::task::spawn_blocking(move || this.review_reply(&id))
            .await
            .map_err(|e| Refusal::Internal(format!("the hand off task failed: {e}")))??;
        let effects = self.pump_blocking().await;
        self.send_effects(effects).await;
        self.wake();
        self.get(run_id)
            .ok_or_else(|| Refusal::NotFound(format!("no run {run_id:?}")))
    }

    /// The run was closed or archived: a review never handed off is dropped, and every note
    /// whose answering round never reported moves to `Inbox/archive/` with it.
    fn drop_ready_reviews(&self, dir: &Path) {
        let now = rfc(now_ms());
        let mut paths = Vec::new();
        let _ = update_run(dir, |r| {
            for v in r.reviews.iter_mut() {
                if v.status == ReviewStatus::Ready {
                    v.status = ReviewStatus::Dropped;
                    v.finished_at.get_or_insert_with(|| now.clone());
                }
                if v.answered_at.is_none() {
                    if let Some(p) = &v.path {
                        paths.push(p.clone());
                    }
                }
            }
        });
        for p in paths {
            archive_note(&self.notes_root, &p);
        }
    }

    /// The notes of the reviews at `answering` move to `Inbox/archive/` as the answer's report
    /// is written; their paths now.
    fn archive_answered_notes(&self, rec: &RunRecord, answering: &[usize]) -> Vec<String> {
        answering
            .iter()
            .filter_map(|&i| rec.reviews.get(i).and_then(|v| v.path.as_deref()))
            .map(|p| archive_note(&self.notes_root, p).unwrap_or_else(|| p.to_string()))
            .collect()
    }

    /// A cloud Job's report, before it is written ([`crate::devjob::DevJobs`]'s finalize), marked
    /// for its review as a Studio round's is ([`HostRuns::review_marks`]): the Job that answers
    /// a review cycle is checked for leaks in what it pushed (pull request `pull`'s head, fetched
    /// read only into a scratch checkout the bridge removes at once) and in the run's pull
    /// requests, and the cycle's notes are archived and linked. `status` is what the Job ended
    /// as. A Job no run owns, or not its run's current one, gets the report back unchanged.
    /// Returns the report and what the leak check found.
    pub async fn cloud_report_marks(
        &self,
        job: &str,
        report: String,
        status: RunStatus,
        pull: Option<&str>,
    ) -> (String, Vec<String>) {
        let found = self.runs().into_iter().find(|(_, r)| {
            r.status == RunStatus::Running
                && r.cloud.as_ref().and_then(|c| c.job_name.as_deref()) == Some(job)
        });
        let Some((dir, rec)) = found else {
            return (report, Vec::new());
        };
        let Some(round) = rec.round().cloned() else {
            return (report, Vec::new());
        };
        let scratch = dir.join(REVIEW_ANSWER_DIR);
        let number = pull.and_then(pull_number);
        let head = match number.filter(|_| rec.reviews.iter().any(|v| v.answers(round.n))) {
            Some(n) => {
                let (root, repo) = (self.settings.root.clone(), rec.repo.clone());
                let (url, at) = (self.clone_url(&rec.repo), scratch.clone());
                tokio::task::spawn_blocking(move || {
                    let head = git::fetch_pull_head(&root, &repo, &url, n)?;
                    git::add_detached_worktree(&root, &repo, &at, &head)?;
                    Ok::<_, String>(head)
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
                .map_err(|e| {
                    eprintln!(
                        "jesse-bridge: hostrun {}: the answer's commits could not be read: {e}",
                        rec.run_id
                    )
                })
                .ok()
            }
            None => None,
        };
        let (text, answering, leaks) = self
            .review_marks(
                &rec,
                round.n,
                round.report_path.is_none(),
                status,
                report,
                &scratch,
                head.as_deref().unwrap_or("HEAD"),
            )
            .await;
        if head.is_some() {
            let (root, repo) = (self.settings.root.clone(), rec.repo.clone());
            let _ = tokio::task::spawn_blocking(move || {
                git::remove_detached_worktree(&root, &repo, &scratch)
            })
            .await;
        }
        let notes = self.archive_answered_notes(&rec, &answering);
        (with_note_links(text, &notes), leaks)
    }

    /// What a finished round's report says of its review, first: the ANSWERING ROUND of a
    /// review cycle that was handed off leads with `UNREVIEWED:` when no review of it ran (only a
    /// record from before DJ48), with
    /// `PARTLY REVIEWED:` when only some did, and with any `REVIEW LEAK:` the check found over
    /// every review that ran, reading the answer's commits in `checkout` from the head that was
    /// reviewed to `head`; a run none of whose default reviewers could review at the start ran
    /// as an ordinary run, and its reported rounds say so. `fresh` is a round whose report is not
    /// yet written. A Studio round ([`HostRuns::finalize`], its worktree at `HEAD`) and a cloud
    /// Job ([`HostRuns::cloud_report_marks`], a scratch checkout of what it pushed) both come
    /// here. Returns the report, the reviews the round answers and what the leak check found.
    #[allow(clippy::too_many_arguments)]
    async fn review_marks(
        &self,
        rec: &RunRecord,
        round_n: u32,
        fresh: bool,
        status: RunStatus,
        mut report: String,
        checkout: &Path,
        head: &str,
    ) -> (String, Vec<usize>, Vec<String>) {
        let run_id = rec.run_id.as_str();
        // THE ANSWERING ROUND of a review cycle that was handed off: when no review of it ran
        // the report leads with `UNREVIEWED:`, when only some did with `PARTLY REVIEWED:`, and
        // with any `REVIEW LEAK:` the check found over every review that ran.
        let answering: Vec<usize> = rec
            .reviews
            .iter()
            .enumerate()
            .filter(|(_, v)| v.answers(round_n))
            .map(|(i, _)| i)
            .collect();
        let mut leaks = Vec::new();
        if !answering.is_empty() && fresh {
            let members: Vec<Review> = answering.iter().map(|&i| rec.reviews[i].clone()).collect();
            let ran: Vec<Review> = members
                .iter()
                .filter(|v| v.status != ReviewStatus::Failed)
                .cloned()
                .collect();
            if ran.is_empty() {
                report =
                    review::ensure_unreviewed(&report, &Self::unreviewed_reason(rec, &members));
            } else {
                let failed = Self::cycle_failures(rec, &members);
                let fallbacks = Self::cycle_fallbacks(&members);
                if !failed.is_empty() {
                    report = review::ensure_partly(&report, &failed);
                    if !fallbacks.is_empty() {
                        report =
                            review::with_second_line(&report, &review::fallback_line(&fallbacks));
                    }
                } else if !fallbacks.is_empty() {
                    report = review::ensure_fallback(&report, &fallbacks);
                }
                let status_first = !failed.is_empty() || !fallbacks.is_empty();
                leaks = self
                    .review_leaks(checkout, head, rec, &members, &report)
                    .await;
                if let Some(line) = review::leak_line(&leaks) {
                    eprintln!("jesse-bridge: hostrun {run_id} round {round_n}: {line}");
                    // `PARTLY REVIEWED:` or `REVIEWED BY FALLBACK:` stays the first line; the
                    // leak follows it.
                    report = if status_first {
                        review::with_second_line(&report, &line)
                    } else {
                        format!("{line}\n\n{report}")
                    };
                }
            }
        }
        // A run whose default reviewers could none of them review at the start ran as an
        // ordinary run: its finished reports say so first.
        if answering.is_empty()
            && fresh
            && rec.reviewer_ids().is_empty()
            && !rec.reviewers_skipped.is_empty()
            && status == RunStatus::Reported
        {
            let why = rec
                .reviewers_skipped
                .iter()
                .map(review::Skipped::line)
                .collect::<Vec<_>>()
                .join("; ");
            report = review::ensure_unreviewed(&report, &why);
        }
        (report, answering, leaks)
    }

    /// The leak check of an answering round: its new commit messages, the added lines of its
    /// diff (both from the head that was reviewed to the worktree's head), and the title and
    /// body of the run's pull requests, for [`review::leak_terms_all`] of every review of the
    /// cycle, the ones that failed included (the hand off named them). Never blocks anything.
    async fn review_leaks(
        &self,
        checkout: &Path,
        head: &str,
        rec: &RunRecord,
        members: &[Review],
        report: &str,
    ) -> Vec<String> {
        let Some(from) = members.iter().find_map(|v| v.head.clone()) else {
            return Vec::new();
        };
        let terms = review::leak_terms_all(members);
        let worktree = checkout.to_path_buf();
        let head = head.to_string();
        let forge = self.forge.clone();
        let url = pull_request_url(report);
        let (repo, branch) = (rec.repo.clone(), rec.branch.clone());
        tokio::task::spawn_blocking(move || {
            let mut places: Vec<(String, String)> = Vec::new();
            if worktree.exists() {
                for (id, msg) in review::commit_messages(&worktree, &from, &head) {
                    places.push((format!("commit {id} message"), msg));
                }
                if let Ok(d) = review::diff(&worktree, &from, &head) {
                    let mut by_file: BTreeMap<String, String> = BTreeMap::new();
                    for (file, line) in review::added_lines(&d) {
                        let t = by_file.entry(file).or_default();
                        t.push_str(&line);
                        t.push('\n');
                    }
                    for (file, text) in by_file {
                        places.push((format!("{file} (added lines)"), text));
                    }
                }
            }
            if !is_local_repo(&repo) {
                if let Some(gh) = forge.github() {
                    let mut pulls = gh.pulls_for_branch(&repo, &branch).unwrap_or_default();
                    if let Some(u) = url.as_deref() {
                        if !pulls.iter().any(|p| p.url == u) {
                            if let Some(p) = gh.pull(u) {
                                pulls.push(p);
                            }
                        }
                    }
                    for p in pulls {
                        places.push((format!("pull request {} title", p.url), p.title.clone()));
                        places.push((format!("pull request {} body", p.url), p.body.clone()));
                    }
                }
            }
            review::leak_hits(&terms, &places)
        })
        .await
        .unwrap_or_default()
    }

    // ---- THE WATCHER -------------------------------------------------------------------

    /// The synchronous half of a pass over running runs: escalate a cancel, notice an
    /// interrupted or quiet run. Returns the pushes, and the runs with a finished round.
    pub fn scan(&self, now: u64) -> (Vec<Effect>, Vec<String>) {
        let mut effects = Vec::new();
        let mut finished = Vec::new();
        // Every run this scan interrupts or finds stalled shares one attention reconcile.
        let mut stuck = false;
        for (dir, r) in self.runs() {
            // A run on the cloud has no runner here: the cloud's watcher follows its Job.
            if r.status != RunStatus::Running || r.on_cloud() {
                continue;
            }
            if r.messages.iter().any(RunMessage::waiting) {
                self.sync_messages(&r.run_id);
            }
            let Some(round) = r.round().cloned() else {
                continue;
            };
            // The runner records the agent's process group once the agent has spawned (a launch
            // clears it first): the run has started, and its start turn goes now, ahead of the
            // report of a round that already ended. The record is touched only while one is due.
            if r.start_turn == Some(StartTurn::Due) && r.pgid.is_some() {
                if let Some(text) = claim_start_turn(&dir) {
                    effects.push(Effect::StartTurn {
                        run_id: r.run_id.clone(),
                        text,
                    });
                }
            }
            if read_exit(&dir).is_some_and(|e| e.round == round.n) {
                finished.push(r.run_id.clone());
                continue;
            }
            let label = self.settings.label(&r.run_id);
            // A land round past its agent budget (DJ76): SIGTERM now, the same SIGKILL after
            // the grace as a cancel. Its end hands the work to a normal round.
            // Only a round stamped with its budget when it was queued: one queued before the
            // budget existed runs on as it was started.
            let budget = land::land_budget(&r);
            if let Some(minutes) = budget.filter(|m| {
                round.cancel_requested_at.is_none()
                    && round.budget_stopped_at.is_none()
                    && ms_opt(&round.started_at)
                        .is_some_and(|s| now.saturating_sub(s) >= m.saturating_mul(60_000))
            }) {
                let at = rfc(now);
                let n = round.n;
                let _ = update_run(&dir, |x| {
                    if let Some(cur) = x.round_mut().filter(|c| c.n == n) {
                        cur.budget_stopped_at = Some(at.clone());
                    }
                });
                match r.pgid {
                    Some(pg) => {
                        sys::signal_group(pg, libc::SIGTERM);
                    }
                    None => {
                        let _ = self.launcher.bootout(&label);
                    }
                }
                eprintln!(
                    "jesse-bridge: hostrun {}: its land round ran past its {} minute agent \
                     budget; stopping it",
                    r.run_id, minutes
                );
                continue;
            }
            // Cancel, or a land round stopped at its budget: SIGKILL once the grace is over.
            if let Some(asked) =
                ms_opt(&round.cancel_requested_at).or(ms_opt(&round.budget_stopped_at))
            {
                if now.saturating_sub(asked) >= CANCEL_GRACE_MS {
                    if let Some(pg) = r.pgid {
                        if sys::group_alive(pg) {
                            eprintln!(
                                "jesse-bridge: hostrun {}: SIGKILL after the grace",
                                r.run_id
                            );
                            sys::signal_group(pg, libc::SIGKILL);
                        }
                    }
                }
            }
            let round_age = ms_opt(&round.started_at)
                .map(|s| now.saturating_sub(s))
                .unwrap_or(u64::MAX);
            if round_age >= INTERRUPT_SETTLE_MS && !self.launcher.is_running(&label) {
                // The runner may have written its exit and gone between the two reads.
                if read_exit(&dir).is_some_and(|e| e.round == round.n) {
                    finished.push(r.run_id.clone());
                    continue;
                }
                if round.cancel_requested_at.is_some() || round.budget_stopped_at.is_some() {
                    let _ = write_exit(
                        &dir,
                        &ExitInfo {
                            round: round.n,
                            code: None,
                            signal: Some(libc::SIGKILL),
                            ended_at: rfc(now),
                        },
                    );
                    finished.push(r.run_id.clone());
                    continue;
                }
                let at = rfc(now);
                let _ = update_run(&dir, |x| {
                    x.status = RunStatus::Interrupted;
                    x.stalled_since = None;
                    x.finished_at = Some(at.clone());
                    x.pgid = None;
                    if let Some(cur) = x.round_mut() {
                        cur.finished_at = Some(at.clone());
                        cur.outcome = Some(RunStatus::Interrupted);
                    }
                });
                eprintln!(
                    "jesse-bridge: hostrun {}: INTERRUPTED (no runner, no exit)",
                    r.run_id
                );
                save_on_stop(&self.settings.root, &dir, &r);
                remove_stop_build_output(&dir, &r, now);
                // One automatic round, unless this run already had one since its last
                // completed round: a second interruption waits for a person.
                let resumed = self.settings.auto_resume_interrupted && !r.restart_resumed && {
                    let _gate = lock(&self.gate);
                    match self.queue_round_locked(&r.run_id, RESTART_TEXT, Some(AUTO_RESTART)) {
                        Ok(_) => true,
                        Err(e) => {
                            eprintln!(
                                "jesse-bridge: hostrun {}: not resumed: {}",
                                r.run_id,
                                e.message()
                            );
                            false
                        }
                    }
                };
                if resumed {
                    effects.push(Effect::Push {
                        title: "Run interrupted".into(),
                        body: format!(
                            "{} stopped with no exit (a reboot or a crash). Resuming it once.",
                            r.run_id
                        ),
                        run_id: r.run_id.clone(),
                    });
                } else {
                    stuck = true;
                }
                continue;
            }
            // Quiet: one push, never a kill. A new event clears it.
            let last = ms_opt(&r.last_event_at).or(ms_opt(&round.started_at));
            match (&r.stalled_since, last) {
                (Some(since), Some(l)) if ms_of(since).is_some_and(|s| l > s) => {
                    let _ = update_run(&dir, |x| {
                        x.stalled_since = None;
                        x.clear_answered();
                    });
                }
                (None, Some(l))
                    if now.saturating_sub(l) >= self.settings.stall_minutes * 60_000 =>
                {
                    let at = rfc(now);
                    let _ = update_run(&dir, |x| x.stalled_since = Some(at.clone()));
                    stuck = true;
                }
                _ => {}
            }
        }
        if stuck {
            effects.extend(self.reconcile_attention(now, &HashMap::new(), false));
        }
        (effects, finished)
    }

    /// Report one finished round: the Inbox file (once), the record, the push and the turn.
    async fn finalize(self: &Arc<Self>, run_id: &str, now: u64) -> Result<(), String> {
        let Some(sink) = self.sink.get().cloned() else {
            return Ok(());
        };
        let dir = self.settings.run_dir(run_id);
        let rec = read_run(&dir)?;
        let Some(round) = rec.round().cloned() else {
            return Ok(());
        };
        let Some(exit) = read_exit(&dir).filter(|e| e.round == round.n) else {
            return Ok(());
        };
        // Only Claude's account pauses a run: a Codex or Kimi round is never Claude's limit.
        if round.cancel_requested_at.is_none() && rec.author() == author::Author::Claude {
            let events = stream::read_stream_from(&dir, round.stream_offset);
            if let Some(hit) = stream::usage_limit(&events) {
                return self.pause_for_limit(&dir, &rec, &exit, hit, &sink).await;
            }
        }
        let report = round_report(&dir, &round);
        let mut status = round_status(&round, &exit, &report);
        // A land round whose work needs a normal round (DJ76): stopped at its agent budget, or
        // its agent said so. Its report leads with the line, and its next round is queued as a
        // normal one below. A question for Jeremy, or a cancel, wins.
        let budget = land::land_budget(&rec);
        let handoff =
            if budget.is_none() || matches!(status, RunStatus::Cancelled | RunStatus::NeedsYou) {
                None
            } else if round.budget_stopped_at.is_some() {
                budget.map(land::over_budget_reason)
            } else if land::asks_normal_round(&report) {
                Some(land::ASKED_REASON.to_string())
            } else {
                None
            };
        let report = match &handoff {
            Some(why) => format!("{}\n\n{report}", land::handoff_line(why)),
            None => report,
        };
        // Stopped at its budget, it did not finish: not a report of finished work.
        if round.budget_stopped_at.is_some() && status == RunStatus::Reported {
            status = RunStatus::Failed;
        }
        // A round that stopped on `main`'s red (DJ77): its next round waits for `main`, below.
        let blocked =
            (status == RunStatus::Reported && handoff.is_none() && self.main_red_hold_on())
                .then(|| mainhealth::blocked_by_main_red(&report))
                .flatten();
        // The pull request an `AWAITING MERGE:` report names, read before anything is put above
        // its first line.
        let wait = (status == RunStatus::AwaitingMerge)
            .then(|| awaiting_merge_pull(&report))
            .flatten();
        let worktree = dir.join(WORKTREE_DIR);
        let (mut report, answering, leaks) = self
            .review_marks(
                &rec,
                round.n,
                round.report_path.is_none(),
                status,
                report,
                &worktree,
                "HEAD",
            )
            .await;
        // NO AI ATTRIBUTION, the backstop: what the round pushed is read back, and a hit makes
        // the run `needs_you` with the `ATTRIBUTION:` line first, so the Inbox report and the
        // push both lead with it.
        let hits = self.attribution_hits(&rec, &report).await;
        if let Some(line) = crate::attribution::report_line(&hits) {
            eprintln!("jesse-bridge: hostrun {run_id} round {}: {line}", round.n);
            report = format!("{line}\n\n{report}");
            status = RunStatus::NeedsYou;
        }
        // A REVIEWED run's first round that pushed work: when it reported or waits for a merge,
        // nothing is posted and nobody is told; the run goes `reviewing`, once, and the watcher
        // runs the review and hands it off. When it asked a question it is reported as usual
        // and stays `needs_you`; its review runs meanwhile, and its findings go with the reply.
        let mut review_meanwhile = false;
        if round.report_path.is_none() && rec.starts_review(status, true) && {
            let (d, r) = (dir.clone(), rec.clone());
            tokio::task::spawn_blocking(move || left_work(&d, &r))
                .await
                .unwrap_or(true)
        } {
            if status != RunStatus::NeedsYou {
                return self.begin_start_review(&dir, &exit, status).await;
            }
            review_meanwhile = true;
        }
        // The review it opens meanwhile is picked against the author of the round that made
        // the head.
        let head_subs = if review_meanwhile {
            self.stand_down_for_head(&rec, || self.studio_claude_held(now_ms()))
        } else {
            Vec::new()
        };
        // NOTHING LOST: a message the hook never delivered is named in the report, and goes at
        // the head of the next round when there is one.
        let rec = self.sync_messages(run_id).unwrap_or(rec);
        let report = with_undelivered(report, &rec);
        // NOTHING LOST: what the round left that exists only on this machine is saved off it now,
        // whatever the round came to. A failed save is reported, never a reason to stop.
        let mut saved_lines = {
            let (root, d, r) = (self.settings.root.clone(), dir.clone(), rec.clone());
            tokio::task::spawn_blocking(move || save_on_stop(&root, &d, &r))
                .await
                .unwrap_or_else(|e| vec![format!("The run's work could not be saved: {e}.")])
        };
        // Then its build output goes, once the work is saved: a stopped run rebuilds if it is
        // continued. A paused run keeps it.
        if drops_build_output(status) {
            let (d, r) = (dir.clone(), rec.clone());
            let line =
                tokio::task::spawn_blocking(move || remove_stop_build_output(&d, &r, now_ms()))
                    .await
                    .ok()
                    .flatten();
            saved_lines.extend(line);
        }
        saved_lines.extend(mergebase::steers_line(&rec));
        // The answering round's note moves to `Inbox/archive/` as its report is written, and
        // the report links it where it now is.
        let notes_now = self.archive_answered_notes(&rec, &answering);
        let rel = match round
            .report_path
            .clone()
            .or_else(|| find_existing_report(&self.notes_root, run_id, round.n))
        {
            Some(rel) => rel,
            None => {
                let date = chrono::Local::now().format("%Y-%m-%d").to_string();
                let rel = report_rel_path(&date, run_id, round.n);
                let local_main = if is_local_repo(&rec.repo) {
                    let (root, repo) = (self.settings.root.clone(), rec.repo.clone());
                    tokio::task::spawn_blocking(move || git::local_main_sha(&root, &repo))
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                };
                let text = with_note_links(
                    with_saved_lines(
                        render_inbox_with(&rec, round.n, status, &report, local_main.as_deref()),
                        &saved_lines,
                    ),
                    &notes_now,
                );
                write_report(&self.notes_root, &sink.broker, run_id, &rel, &text).await?;
                eprintln!(
                    "jesse-bridge: hostrun REPORT {run_id} round {} {} at {rel}",
                    round.n,
                    status.label()
                );
                rel
            }
        };
        let worktree = dir.join(WORKTREE_DIR);
        let derived = sys::derived_data_for(&self.settings.derived_data_root, &worktree);
        let dir2 = dir.clone();
        let bytes = tokio::task::spawn_blocking(move || sys::tree_bytes(&dir2))
            .await
            .unwrap_or(0);
        let at = exit.ended_at.clone();
        let rel2 = rel.clone();
        // An attribution hit made it `needs_you`: then nothing is watched. GitHub is not asked
        // here: the watch's first check, off the pass, reads the pull request and sends the
        // one "Merge needed" push only if it is still open.
        let wait = wait
            .filter(|_| status == RunStatus::AwaitingMerge)
            .map(|w| MergeWait {
                since: at.clone(),
                ..w
            });
        // A run that merges, reported with its pull request named and not held for its review:
        // the land sweep reads that pull request at its next pass ([`land`]). GitHub is not
        // asked here.
        let land_url = (status == RunStatus::Reported
            && !rec.held_for_review()
            && handoff.is_none()
            && self.lands(&rec))
        .then(|| land::run_pull_url(&report, &rec.repo))
        .flatten();
        let rec = update_run(&dir, |r| {
            r.status = status;
            if let Some(w) = &wait {
                r.merge_wait = Some(w.clone());
            }
            if let Some(url) = &land_url {
                r.landing = Some(Landing::after_round(r.landing.take(), url.clone()));
            }
            r.finished_at = Some(at.clone());
            r.stalled_since = None;
            r.pgid = None;
            r.disk_bytes = Some(bytes);
            // A completed round: the next interruption may resume by itself again, and this
            // round got past any usage limit.
            r.restart_resumed = false;
            r.limit_pushed = false;
            r.resume_at = None;
            for d in &derived {
                let d = d.to_string_lossy().into_owned();
                if !r.derived_data.contains(&d) {
                    r.derived_data.push(d);
                }
            }
            if let Some(cur) = r.round_mut() {
                cur.report_path = Some(rel2.clone());
                cur.finished_at = Some(at.clone());
                cur.outcome = Some(status);
                cur.exit_code = exit.code;
                cur.signal = exit.signal;
            }
            if let Some(why) = &handoff {
                if let Some(cur) = r.round_mut() {
                    cur.handed_off = Some(why.clone());
                }
            } else if settles_without_merge_wait(status) {
                r.note_attention(now, &report, None);
            }
            r.mark_answered_at(&answering, &at, &leaks);
            if review_meanwhile && !r.reviews.iter().any(|v| v.origin == review::ORIGIN_START) {
                apply_stand_down(r, &head_subs);
                r.push_start_cycle(&rfc(now_ms()));
            }
        })?;
        if review_meanwhile {
            eprintln!(
                "jesse-bridge: hostrun {run_id} round {} NEEDS YOU, REVIEWING meanwhile \
                 (reviewers {})",
                round.n,
                rec.reviewer_ids().join(", ")
            );
            self.wake();
        }
        if matches!(
            status,
            RunStatus::Reported | RunStatus::NeedsYou | RunStatus::AwaitingMerge
        ) && rec.author() == author::Author::Claude
        {
            self.lift_limit(now_ms());
        }
        if rec.round().is_some_and(|r| r.notified) {
            return Ok(());
        }
        // The normal round the land round handed off to (DJ76), and its one push in place of
        // the round's own.
        if let Some(why) = &handoff {
            let queued = self.queue_handoff(rec.clone(), why, None);
            // The land round's own round is the one notified: the new one has not run.
            let _ = update_run(&dir, |r| {
                if let Some(x) = r.rounds.iter_mut().find(|x| x.n == round.n) {
                    x.notified = true;
                }
            });
            if queued.status == RunStatus::Queued {
                self.push_handoff(&queued).await;
                if let Some(note) = &rec.strand {
                    self.send_turn(report_turn_text(run_id, note, &rel)).await;
                }
                self.wake();
                return Ok(());
            }
            if settles_without_merge_wait(queued.status) {
                self.alert_now(now).await;
            }
            return Ok(());
        }
        // Blocked by `main`'s red (DJ77): the run waits queued for `main`, with one push saying
        // so in place of the round's own. Not Needs me, no alert. One whose round could not be
        // queued is reported as usual.
        if let Some(named) = blocked.filter(|_| status == RunStatus::Reported) {
            // Off the async worker: it may ask GitHub and origin.
            let (this, r) = (self.clone(), rec.clone());
            let held = tokio::task::spawn_blocking(move || this.hold_for_main_red(r, &named))
                .await
                .unwrap_or_else(|_| rec.clone());
            if held.status == RunStatus::Queued && held.main_red.is_some() {
                let _ = update_run(&dir, |r| {
                    if let Some(x) = r.rounds.iter_mut().find(|x| x.n == round.n) {
                        x.notified = true;
                    }
                });
                self.push_main_red(&held).await;
                if let Some(note) = &rec.strand {
                    self.send_turn(report_turn_text(run_id, note, &rel)).await;
                }
                self.wake();
                return Ok(());
            }
        }
        // A local repository's readable copy of `main`, once per finished round.
        if let Some(checkout) = self.settings.local_checkout(&rec.repo) {
            let (root, repo) = (self.settings.root.clone(), rec.repo.clone());
            let res = tokio::task::spawn_blocking(move || {
                git::update_local_checkout(&root, &repo, &checkout)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            if let Err(e) = res {
                eprintln!(
                    "jesse-bridge: hostrun {run_id}: the readable checkout of {}: {e}",
                    rec.repo
                );
            }
        }
        // An `awaiting_merge` round's push is the watch's first check's to send.
        let waiting = rec.status == RunStatus::AwaitingMerge && rec.merge_wait.is_some();
        if settles_without_merge_wait(status) {
            self.alert_now(now).await;
        } else if let Some(n) = sink.notifier.as_ref().filter(|_| !waiting) {
            let title = format!("Run {run_id} {}", status.outcome());
            let body: String = first_line(&report).chars().take(180).collect();
            n.notify(title, body, run_id.to_string()).await;
        }
        if let Some(note) = &rec.strand {
            self.send_turn(report_turn_text(run_id, note, &rel)).await;
        }
        update_run(&dir, |r| {
            if let Some(cur) = r.round_mut() {
                cur.notified = true;
            }
        })?;
        Ok(())
    }

    /// Rewrite the `outcome:` line of a run's Inbox report at `rel` to say `status`, under the
    /// same write lock a report is written with. A report moved or archived since is left as
    /// it is; a failed write is logged.
    async fn restate_report_outcome(&self, run_id: &str, rel: &str, status: RunStatus) {
        let Some(sink) = self.sink.get().cloned() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(self.notes_root.join(rel)) else {
            return;
        };
        let Some(text) = with_outcome(&text, status) else {
            return;
        };
        if let Err(e) = write_report(&self.notes_root, &sink.broker, run_id, rel, &text).await {
            eprintln!("jesse-bridge: hostrun {run_id}: its report's outcome was not updated: {e}");
        }
    }

    /// The post-run attribution check of one finished round: for a GitHub repository, every
    /// pull request whose head is the run's branch (and the one the report names) and every
    /// commit they and the branch carry, read back through the forge; for a local repository,
    /// the commits its clone holds past the run's base, on the branch and on `main`. One entry
    /// per offending pull request or commit; none when nothing was pushed.
    async fn attribution_hits(&self, rec: &RunRecord, report: &str) -> Vec<String> {
        let forge = self.forge.clone();
        let rec = rec.clone();
        let url = pull_request_url(report);
        let root = self.settings.root.clone();
        tokio::task::spawn_blocking(move || {
            if is_local_repo(&rec.repo) {
                let bare = git::bare_path(&root, &rec.repo);
                let base = rec
                    .base_sha
                    .clone()
                    .unwrap_or_else(|| git::LOCAL_DEFAULT_BRANCH.to_string());
                let mut seen = HashSet::new();
                let mut out = Vec::new();
                for head in [rec.branch.as_str(), git::LOCAL_DEFAULT_BRANCH] {
                    if let Some(c) =
                        crate::attribution::local_commits(&bare, &format!("{base}..{head}"))
                    {
                        out.extend(crate::attribution::commit_entries(&c, &mut seen));
                    }
                }
                out
            } else {
                let Some(gh) = forge.github() else {
                    return Vec::new();
                };
                crate::attribution::scan_github(
                    gh,
                    &rec.repo,
                    &rec.branch,
                    rec.default_branch.as_deref().unwrap_or("main"),
                    url.as_deref(),
                )
            }
        })
        .await
        .unwrap_or_default()
    }

    /// A round ended on the plan's usage limit: the run is `paused` until the reset the event
    /// names (else an hour from now), with one push for the whole pause and no Inbox report.
    async fn pause_for_limit(
        &self,
        dir: &Path,
        rec: &RunRecord,
        exit: &ExitInfo,
        hit: stream::UsageLimit,
        sink: &RunSink,
    ) -> Result<(), String> {
        let now = now_ms();
        let resume = hit
            .resets_at_ms
            .filter(|&t| t > now)
            .unwrap_or(now.saturating_add(LIMIT_RETRY_MS));
        let resume_at = rfc(resume);
        let at = exit.ended_at.clone();
        let (code, signal) = (exit.code, exit.signal);
        let updated = update_run(dir, |r| {
            r.status = RunStatus::Paused;
            r.resume_at = Some(resume_at.clone());
            r.finished_at = Some(at.clone());
            r.waiting_for = None;
            r.stalled_since = None;
            r.pgid = None;
            r.restart_resumed = false;
            if let Some(cur) = r.round_mut() {
                cur.finished_at = Some(at.clone());
                cur.outcome = Some(RunStatus::Paused);
                cur.exit_code = code;
                cur.signal = signal;
                cur.notified = true;
            }
        })?;
        eprintln!(
            "jesse-bridge: hostrun {} PAUSED for the usage limit until {resume_at}",
            rec.run_id
        );
        {
            let (root, d, r) = (
                self.settings.root.clone(),
                dir.to_path_buf(),
                updated.clone(),
            );
            let _ = tokio::task::spawn_blocking(move || save_on_stop(&root, &d, &r)).await;
        }
        if !updated.limit_pushed {
            update_run(dir, |r| r.limit_pushed = true)?;
            if let Some(n) = &sink.notifier {
                n.notify(
                    "Run paused".into(),
                    format!(
                        "{} paused for usage limit until {}",
                        rec.run_id,
                        local_clock(resume, now)
                    ),
                    rec.run_id.clone(),
                )
                .await;
            }
        }
        Ok(())
    }

    /// A round got past the usage limit: every run paused for it resumes at the next pass.
    fn lift_limit(&self, now: u64) {
        let _gate = lock(&self.gate);
        let mut lifted = Vec::new();
        for (dir, r) in self.runs() {
            if r.status == RunStatus::Paused && ms_opt(&r.resume_at).is_some_and(|t| t > now) {
                let at = rfc(now);
                let _ = update_run(&dir, |x| x.resume_at = Some(at.clone()));
                lifted.push(r.run_id.clone());
            }
        }
        let any = !lifted.is_empty();
        // One "Runs resumed" push at the next pass covers them all.
        lock(&self.resumed).extend(lifted);
        if any {
            eprintln!(
                "jesse-bridge: hostrun a round got past the usage limit; resuming paused runs"
            );
            self.wake.notify_one();
        }
    }

    // ---- PACING (DJ43) ---------------------------------------------------------------

    /// Who reads `account`'s usage. An account with none is not paced ([`pace`]).
    pub fn attach_usage(&self, account: PaceAccount, reader: Arc<dyn UsageReader>) {
        lock(&self.usage).insert(account, reader);
    }

    /// `[devjob] pace_five_hour_pct` and `pace_seven_day_pct`.
    pub fn set_pace_settings(&self, s: PaceSettings) {
        *lock(&self.pace_settings) = s;
    }

    /// The hold pacing has on `account` at `now`, if any: none once its reset has come.
    pub fn pace_hold_now(&self, account: PaceAccount, now: u64) -> Option<PaceHold> {
        lock(&self.pace)
            .accounts
            .get(&account)
            .and_then(|a| a.hold.clone())
            .filter(|h| h.until_ms > now)
    }

    /// Whether a run's record waits on `account`: a cloud run's on the cloud's, any other on
    /// the Studio's.
    fn account_of(r: &RunRecord) -> PaceAccount {
        if r.is_cloud() {
            PaceAccount::Cloud
        } else {
            PaceAccount::Studio
        }
    }

    /// Whether `id` reviews on the Studio's own Claude login: a model on the `claude-code`
    /// harness. Another model's review, or one this bridge cannot name, is not paced.
    fn reviews_on_studio_claude(&self, id: &str) -> bool {
        self.check_reviewer(id)
            .is_ok_and(|i| i.harness == crate::harness::CLAUDE_CODE_ID)
    }

    /// The reviewers of `r`'s open review cycle a new review task would run: those not yet
    /// answered. One already answered (`ready`) starts nothing.
    fn open_reviewers(r: &RunRecord) -> Vec<String> {
        r.reviews
            .iter()
            .filter(|v| v.status == ReviewStatus::Running)
            .map(|v| v.reviewer.clone())
            .collect()
    }

    /// Whether a review task for `r` would start a Claude review on the Studio's account.
    fn review_waits_on_studio(&self, r: &RunRecord) -> bool {
        r.status == RunStatus::Reviewing
            && !lock(&self.reviewing).contains(&r.run_id)
            && Self::open_reviewers(r)
                .iter()
                .any(|id| self.reviews_on_studio_claude(id))
    }

    /// Whether anything waits to start on `account`: a queued run (a new run or a further
    /// round), or for the Studio's, a Claude review. Pacing asks no usage while nothing does.
    fn work_waits_on(&self, account: PaceAccount) -> bool {
        self.runs().iter().any(|(_, r)| {
            (r.status == RunStatus::Queued && Self::account_of(r) == account)
                || (r.status == RunStatus::Queued && account == PaceAccount::Cloud && drainable(r))
                || (account == PaceAccount::Studio && self.review_waits_on_studio(r))
        })
    }

    /// Every queued run of `account` pacing held waits as usual again: its `limit (pacing)`
    /// and the `resume_at` it set are cleared. Their ids.
    fn release_paced(&self, account: PaceAccount) -> Vec<String> {
        let _gate = lock(&self.gate);
        let mut ids = Vec::new();
        for (dir, r) in self.runs() {
            if r.status != RunStatus::Queued
                || r.waiting_for.as_deref() != Some(WAITING_PACING)
                || Self::account_of(&r) != account
            {
                continue;
            }
            let _ = update_run(&dir, |x| {
                if x.status == RunStatus::Queued && x.waiting_for.as_deref() == Some(WAITING_PACING)
                {
                    x.resume_at = None;
                    // A cloud run waits for a cloud slot; a Studio run's wait the pump says.
                    x.waiting_for = x.is_cloud().then(|| WAITING_CLOUD.to_string());
                }
            });
            ids.push(r.run_id.clone());
        }
        ids
    }

    /// **THE PACING DECISION** for `account` at `now`, before any start on it. A hold stands
    /// until its reset with no request. With nothing waiting to start, no request and nothing
    /// held. Otherwise the latest snapshot, refreshed once when older than
    /// [`pace::PACE_STALE_MS`] (or at the hold's reset), at most once per
    /// [`pace::PACE_REQUEST_FLOOR_MS`]; usage that cannot be read holds nothing and is logged
    /// once an hour. A hold that begins pushes "Runs paced" once; one that ends lets every run
    /// it held wait as usual again and pushes "Runs resumed" with how many.
    pub async fn pace_refresh(&self, account: PaceAccount, now: u64) -> Vec<Effect> {
        let _flight = self.pace_flight.lock().await;
        let mut effects = Vec::new();
        let acct = lock(&self.pace)
            .accounts
            .get(&account)
            .cloned()
            .unwrap_or_default();
        let reader = lock(&self.usage).get(&account).cloned();
        let settings = *lock(&self.pace_settings);
        // A hold keeps until its reset with no request: a window's use only grows until then.
        // At the reset it asks once (below), and so ends or moves on to the next window. Newer
        // data that arrived on its own (a turn's `rate_limit_event`) may end it sooner, when
        // the account was reset early; it never asks for any.
        if acct.hold.as_ref().is_some_and(|h| h.until_ms > now) {
            let newer = reader
                .as_ref()
                .and_then(|r| r.latest())
                .filter(|s| acct.decided_at_ms.is_none_or(|d| s.fetched_at_ms > d));
            match newer {
                Some(s) if pace::pace_verdict(&s, &settings, now).is_none() => {}
                _ => return effects,
            }
        }
        // An account nothing can read is never held: once the records a hold from before a
        // restart left are swept, it costs no scan of the runs, only the hourly line.
        if reader.is_none() && acct.swept {
            let mut st = lock(&self.pace);
            let a = st.accounts.entry(account).or_default();
            if a.blind_logged_ms
                .is_none_or(|t| now.saturating_sub(t) >= pace::PACE_BLIND_LOG_MS)
            {
                a.blind_logged_ms = Some(now);
                eprintln!(
                    "jesse-bridge: hostrun PACING blind for {}: its usage cannot be read from \
                     this bridge; starting work as usual",
                    account.label().to_lowercase()
                );
            }
            return effects;
        }
        let waiting = self.work_waits_on(account);
        // `Ok(verdict)` when the usage was read, `Err(why)` when pacing is blind.
        let verdict: Result<Option<PaceHold>, String> =
            if acct.hold.as_ref().is_some_and(|h| h.until_ms > now) {
                // Lifted early by the newer data above.
                Ok(None)
            } else if !waiting {
                Ok(None)
            } else {
                match &reader {
                    None => Err("its usage cannot be read from this bridge".into()),
                    Some(rd) => match pace::freshness(rd.latest(), &acct, now) {
                        pace::Freshness::Fresh(snap) => {
                            Ok(pace::pace_verdict(&snap, &settings, now))
                        }
                        pace::Freshness::Refresh => {
                            lock(&self.pace)
                                .accounts
                                .entry(account)
                                .or_default()
                                .last_request_ms = Some(now);
                            match rd.refresh(now).await {
                                Ok(snap) => Ok(pace::pace_verdict(&snap, &settings, now)),
                                Err(e) => Err(e),
                            }
                        }
                        pace::Freshness::Blind => {
                            Err("its last usage request failed; asking again shortly".into())
                        }
                    },
                }
            };
        let hold = match verdict {
            Ok(h) => h,
            Err(why) => {
                let mut st = lock(&self.pace);
                let a = st.accounts.entry(account).or_default();
                if a.blind_logged_ms
                    .is_none_or(|t| now.saturating_sub(t) >= pace::PACE_BLIND_LOG_MS)
                {
                    a.blind_logged_ms = Some(now);
                    eprintln!(
                        "jesse-bridge: hostrun PACING blind for {}: {why}; starting work as usual",
                        account.label().to_lowercase()
                    );
                }
                None
            }
        };
        let had = acct.hold.is_some();
        match hold {
            Some(h) => {
                let push = {
                    let mut st = lock(&self.pace);
                    let a = st.accounts.entry(account).or_default();
                    let moved = a.hold.as_ref() != Some(&h);
                    a.hold = Some(h.clone());
                    a.decided_at_ms = reader
                        .as_ref()
                        .and_then(|r| r.latest())
                        .map(|s| s.fetched_at_ms);
                    let push = !a.pushed;
                    a.pushed = true;
                    if moved {
                        eprintln!(
                            "jesse-bridge: hostrun PACING {}: {} at {:.0}%, nothing new starts on \
                             it until {}",
                            account.label().to_lowercase(),
                            h.window,
                            h.used_percent,
                            rfc(h.until_ms)
                        );
                    }
                    push
                };
                if push {
                    // The push opens the first run it holds.
                    let first = self
                        .runs()
                        .into_iter()
                        .map(|(_, r)| r)
                        .filter(|r| r.status == RunStatus::Queued && Self::account_of(r) == account)
                        .min_by(queue_order)
                        .map(|r| r.run_id)
                        .unwrap_or_default();
                    effects.push(Effect::Push {
                        title: pace::PACED_TITLE.into(),
                        body: h.push_body(account, now),
                        run_id: first,
                    });
                }
            }
            None => {
                let sweep = {
                    let mut st = lock(&self.pace);
                    let a = st.accounts.entry(account).or_default();
                    a.hold = None;
                    a.pushed = false;
                    !std::mem::replace(&mut a.swept, true)
                };
                // Every run it held: this process's hold, or once after a start, one from
                // before a restart. With neither, no scan.
                let released = if had || sweep {
                    self.release_paced(account)
                } else {
                    Vec::new()
                };
                if had || !released.is_empty() {
                    eprintln!(
                        "jesse-bridge: hostrun PACING {}: the hold is lifted; {} run(s) start again",
                        account.label().to_lowercase(),
                        released.len()
                    );
                }
                if let Some(first) = released.first() {
                    effects.push(Effect::Push {
                        title: pace::RESUMED_TITLE.into(),
                        body: resumed_body(released.len()),
                        run_id: first.clone(),
                    });
                    self.wake.notify_one();
                    if let Some(c) = self.cloud_jobs.get() {
                        c.wake();
                    }
                }
            }
        }
        effects
    }

    /// [`HostRuns::pace_refresh`] for the cloud's account, its pushes sent: the cloud's pass
    /// calls it before it takes a run.
    pub async fn pace_cloud(&self, now: u64) {
        let effects = self.pace_refresh(PaceAccount::Cloud, now).await;
        self.send_effects(effects).await;
    }

    /// The "Runs resumed" push a reactive hold's lift owes, once, if any run was let go.
    pub fn take_resumed(&self) -> Option<Effect> {
        let ids = std::mem::take(&mut *lock(&self.resumed));
        ids.first().map(|first| Effect::Push {
            title: pace::RESUMED_TITLE.into(),
            body: resumed_body(ids.len()),
            run_id: first.clone(),
        })
    }

    /// One watcher pass at `now`.
    pub async fn pass(self: &Arc<Self>, now: u64) {
        let this = self.clone();
        let (effects, finished) = tokio::task::spawn_blocking(move || this.scan(now))
            .await
            .unwrap_or_default();
        self.send_effects(effects).await;
        for id in finished {
            if let Err(e) = self.finalize(&id, now).await {
                eprintln!("jesse-bridge: hostrun {id}: report not written yet: {e}");
            }
        }
        // Pacing, once the rounds that ended are settled, so the reviews and the queue below
        // decide on the Studio account's latest windows.
        let effects = self.pace_refresh(PaceAccount::Studio, now).await;
        self.send_effects(effects).await;
        // Every run waiting on its reviewer gets its review task (again, after a restart).
        self.start_reviews();
        let this = self.clone();
        let _ = tokio::task::spawn_blocking(move || this.close_settled(now)).await;
        let this = self.clone();
        let _ = tokio::task::spawn_blocking(move || this.archive_settled(now)).await;
        self.start_merge_checks(now);
        // Each tracked repository's `main` (DJ77), read on the land check's cadence.
        self.start_main_checks(now).await;
        // The CI pause for the fix of a listed repository's red `main` (DJ87).
        self.start_pause_steps(now).await;
        // The land sweep, beside the merge watch: a run that merges and ended with its pull
        // request open gets its check on its own task ([`land`]).
        self.start_land_checks(now).await;
        // A round that has run for hours on a base that moved is told to merge it (DJ81).
        self.start_merge_steers(now).await;
        self.start_attention(now).await;
        let this = self.clone();
        let _ = tokio::task::spawn_blocking(move || this.resume_due(now)).await;
        let effects = self.pump_blocking().await;
        self.send_effects(effects).await;
        if let Some(e) = self.take_resumed() {
            self.send_effects(vec![e]).await;
        }
        let (cleanup_due, reconcile_due) = {
            let h = lock(&self.house);
            (
                h.last_cleanup_ms
                    .is_none_or(|t| now.saturating_sub(t) >= CLEANUP_EVERY_MS),
                h.last_reconcile_ms
                    .is_none_or(|t| now.saturating_sub(t) >= RECONCILE_EVERY_MS),
            )
        };
        if reconcile_due {
            let this = self.clone();
            let _ = tokio::task::spawn_blocking(move || this.reconcile(now)).await;
        }
        if cleanup_due {
            let this = self.clone();
            let effects = tokio::task::spawn_blocking(move || this.cleanup(now))
                .await
                .unwrap_or_default();
            self.send_effects(effects).await;
        }
    }

    /// The watcher: a pass now, then one every [`WATCH_INTERVAL`] or whenever something wakes it.
    pub async fn run_watcher(self: Arc<Self>) {
        loop {
            self.pass(now_ms()).await;
            tokio::select! {
                _ = tokio::time::sleep(WATCH_INTERVAL) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    pub fn spawn_watcher(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(self.clone().run_watcher())
    }

    // ---- CLEANUP ---------------------------------------------------------------------

    /// Remove a run's build output: `target/` and the DerivedData folders it recorded. Both are
    /// rebuildable, so they go as soon as the run is done with. `extra/` is not build output:
    /// see [`Self::remove_extra`].
    fn remove_build_output(&self, dir: &Path, rec: &RunRecord, now: u64) -> u64 {
        let mut freed = self.remove_tier(dir, rec, TARGET_DIR);
        for d in &rec.derived_data {
            let p = PathBuf::from(d);
            // Only a folder directly under the DerivedData root, which the run recorded.
            if p.parent() != Some(self.settings.derived_data_root.as_path()) || !p.exists() {
                continue;
            }
            freed += sys::tree_bytes(&p);
            if let Err(e) = sys::remove_tree(&p) {
                eprintln!(
                    "jesse-bridge: hostrun {}: could not remove {d}: {e}",
                    rec.run_id
                );
            }
        }
        mark_artifacts_removed(dir, now);
        freed
    }

    /// Remove a run's `extra/` (the further repositories and outputs it made). Only for a run
    /// that is not live, `keep_days` after it finished, and (when the folder holds anything)
    /// after [`Cleanup::extra_warned`] was recorded on an earlier pass.
    fn remove_extra(&self, dir: &Path, rec: &RunRecord, now: u64) -> u64 {
        if rec.status.is_live() {
            return 0;
        }
        let freed = self.remove_tier(dir, rec, EXTRA_DIR);
        eprintln!("jesse-bridge: hostrun {}: extra/ removed", rec.run_id);
        mark_artifacts_removed(dir, now);
        freed
    }

    fn remove_tier(&self, dir: &Path, rec: &RunRecord, tier: &str) -> u64 {
        let p = dir.join(tier);
        if !p.exists() {
            return 0;
        }
        let freed = sys::tree_bytes(&p);
        if let Err(e) = sys::remove_tree(&p) {
            eprintln!(
                "jesse-bridge: hostrun {}: could not remove {tier}/: {e}",
                rec.run_id
            );
        }
        freed
    }

    fn has_build_output(&self, dir: &Path, rec: &RunRecord) -> bool {
        dir.join(TARGET_DIR).exists()
            || rec.derived_data.iter().any(|d| {
                Path::new(d).parent() == Some(self.settings.derived_data_root.as_path())
                    && Path::new(d).exists()
            })
    }

    /// Whether a finished run's `extra/` may be removed now, and if not, why.
    fn extra_due(&self, rec: &RunRecord, now: u64) -> Result<(), &'static str> {
        let Some(fin) = ms_opt(&rec.finished_at) else {
            return Err("no finish time");
        };
        if now.saturating_sub(fin) < self.settings.keep_days * DAY_MS {
            return Err("within keep_days of finishing");
        }
        if !extra_warned_since(rec, fin) {
            return Err("not warned yet");
        }
        Ok(())
    }

    /// Every git worktree of the run's repository inside its directory ([`run_worktrees_of`]).
    fn run_worktrees(&self, dir: &Path, rec: &RunRecord) -> Vec<git::RunWorktree> {
        run_worktrees_of(&self.settings.root, dir, rec)
    }

    /// Remove every worktree of the run ([`HostRuns::run_worktrees`]), each only once its work
    /// is saved ([`git::remove_worktree`]): the bytes freed, and why each one kept was kept. A
    /// save is recorded in `cleanup.saved_ref` and `saved_refs`.
    fn remove_worktrees(&self, dir: &Path, rec: &RunRecord, now: u64) -> (u64, Vec<String>) {
        let own = dir.join(WORKTREE_DIR);
        let mut freed = 0u64;
        let mut kept: Vec<String> = Vec::new();
        for w in self.run_worktrees(dir, rec) {
            let is_own = same_path(&w.path, &own);
            let name = w
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let branch = if is_own {
                rec.branch.clone()
            } else {
                w.branch
                    .clone()
                    .unwrap_or_else(|| format!("{}-{name}", rec.branch))
            };
            let bytes = sys::tree_bytes(&w.path);
            match git::remove_worktree(
                &self.settings.root,
                &rec.repo,
                &w.path,
                &branch,
                &rec.run_id,
            ) {
                Ok(saved) => {
                    freed += bytes;
                    let at = rfc(now);
                    let _ = update_run(dir, |r| {
                        if is_own {
                            r.cleanup.worktree_removed = Some(at.clone());
                        }
                        r.cleanup.kept = false;
                        if let Some(s) = &saved {
                            r.cleanup.saved_ref = Some(s.name.clone());
                            push_saved(&mut r.saved_refs, s);
                        }
                    });
                    match &saved {
                        Some(sv) => eprintln!(
                            "jesse-bridge: hostrun {}: worktree {name} removed; {}",
                            rec.run_id,
                            sv.report_line()
                        ),
                        None => {
                            eprintln!(
                                "jesse-bridge: hostrun {}: worktree {name} removed",
                                rec.run_id
                            )
                        }
                    }
                }
                Err(e) => {
                    eprintln!("jesse-bridge: hostrun {}: KEPT: {e}", rec.run_id);
                    kept.push(e);
                }
            }
        }
        (freed, kept)
    }

    /// The clone URL for a run's repository: none for a local repository, which has no remote.
    fn clone_url(&self, repo: &str) -> String {
        if is_local_repo(repo) {
            String::new()
        } else {
            self.settings.repo_url(repo)
        }
    }

    /// Whether a finished run's pull request is merged or closed, or its branch (seen on origin
    /// before) is gone from it. Records a sighting of the branch. A local repository has no
    /// pull request and the forge is never asked: its run is done with once its branch is in
    /// its `main` and its worktree holds nothing uncommitted.
    fn merged_or_gone(&self, dir: &Path, rec: &RunRecord) -> bool {
        if is_local_repo(&rec.repo) {
            let bare = git::bare_path(&self.settings.root, &rec.repo);
            let wt = dir.join(WORKTREE_DIR);
            return git::merged_into_local_main(&bare, &rec.branch) == Some(true)
                && (!wt.exists() || git::worktree_clean(&wt));
        }
        if matches!(
            self.forge.pr_state(&rec.repo, &rec.branch),
            Some(PrState::Merged | PrState::Closed)
        ) {
            return true;
        }
        match git::branch_on_origin(&self.settings.root, &rec.repo, &rec.branch) {
            Some(true) => {
                if !rec.cleanup.branch_seen_on_origin {
                    let _ = update_run(dir, |r| r.cleanup.branch_seen_on_origin = true);
                }
                false
            }
            Some(false) => rec.cleanup.branch_seen_on_origin,
            None => false,
        }
    }

    /// The `CARGO_TARGET_DIR` the run's agent builds into ([`runner::build_dirs`]).
    fn run_target_dir(&self, dir: &Path, rec: &RunRecord) -> PathBuf {
        let file = rec
            .env_file
            .as_deref()
            .and_then(|p| read_env_file(Path::new(p)).ok())
            .unwrap_or_default();
        let [(_, target), _] = runner::build_dirs(dir, &file, &rec.agent_env);
        PathBuf::from(target)
    }

    /// The live cap of one running Studio run ([`disk::live_cap`]): with more than one cargo build
    /// folder in its run directory, each but its `CARGO_TARGET_DIR` that nothing wrote to in the
    /// last 30 minutes goes. The bytes freed.
    fn live_cap(&self, dir: &Path, rec: &RunRecord, now: u64) -> u64 {
        if rec.status != RunStatus::Running || rec.on_cloud() {
            return 0;
        }
        let own = self.run_target_dir(dir, rec);
        let extra = disk::live_cap(dir, &own, now);
        if extra.is_empty() {
            return 0;
        }
        let freed = disk::remove_all(&extra);
        let names: Vec<String> = extra
            .iter()
            .map(|p| {
                p.strip_prefix(dir)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        eprintln!(
            "jesse-bridge: hostrun {}: LIVE CAP removed idle build folders {} ({}); kept {}",
            rec.run_id,
            names.join(", "),
            disk::size(freed),
            own.display()
        );
        freed
    }

    /// The orphan sweep of the system temp folders ([`disk::orphan_sweep`]) with the settings'
    /// roots and age, the bridge's uid, and `lsof` over every running Studio run's agent. The
    /// bytes freed.
    fn sweep_orphans(&self, now: u64) -> u64 {
        if self.settings.sweep_roots.is_empty() {
            return 0;
        }
        lock(&self.house).last_sweep_ms = Some(now);
        let pgids: Vec<i32> = self
            .runs()
            .iter()
            .filter(|(_, r)| r.status == RunStatus::Running && !r.on_cloud())
            .filter_map(|(_, r)| r.pgid)
            .collect();
        // A running run whose agent has not recorded its group yet cannot be checked.
        let unknown = self
            .runs()
            .iter()
            .any(|(_, r)| r.status == RunStatus::Running && !r.on_cloud() && r.pgid.is_none());
        let cmd = self.commands();
        let open: std::cell::OnceCell<Option<Vec<PathBuf>>> = std::cell::OnceCell::new();
        let in_use = |p: &Path| -> Option<bool> {
            if unknown {
                return None;
            }
            let open = open
                .get_or_init(|| disk::open_paths(&*cmd, &pgids))
                .as_ref()?;
            let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            Some(
                open.iter()
                    .any(|o| o.starts_with(p) || o.starts_with(&real)),
            )
        };
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let removed = disk::orphan_sweep(&disk::Sweep {
            roots: &self.settings.sweep_roots,
            uid,
            now,
            min_age_ms: self.settings.sweep_min_age_ms,
            in_use: &in_use,
        });
        removed.iter().map(|(_, b)| *b).sum()
    }

    /// The Docker prune ([`disk::docker_prune`]) when it is on and its last run is at least
    /// `every` ms old ([`disk::DOCKER_STAMP`]). The bytes Docker reported reclaimed.
    fn docker_step(&self, now: u64, every: u64) -> u64 {
        if !self.settings.docker_prune {
            return 0;
        }
        if disk::docker_stamp(&self.settings.root).is_some_and(|t| now.saturating_sub(t) < every) {
            return 0;
        }
        let r = disk::docker_prune(&*self.commands());
        if r.skipped.is_none() {
            disk::write_docker_stamp(&self.settings.root, now);
            eprintln!(
                "jesse-bridge: hostrun DOCKER PRUNE reclaimed {} in all",
                disk::size(r.reclaimed())
            );
        }
        r.reclaimed()
    }

    /// The hourly cleanup. Build output goes early, worktrees later, `extra/` only `keep_days`
    /// after the run finished (a day after a warning push), run directories never. A running
    /// run's idle extra build folders go ([`HostRuns::live_cap`]), then the orphan sweep of the
    /// system temp folders and, once a day, the Docker prune run, then the space pass.
    pub fn cleanup(&self, now: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        lock(&self.house).last_cleanup_ms = Some(now);
        let _gate = lock(&self.gate);
        for (dir, rec) in self.runs() {
            if rec.status == RunStatus::Running {
                self.live_cap(&dir, &rec, now);
                continue;
            }
            if !rec.status.is_finished() {
                continue;
            }
            let Some(fin) = ms_opt(&rec.finished_at) else {
                continue;
            };
            let age = now.saturating_sub(fin);
            let past_keep = age >= self.settings.keep_days * DAY_MS;
            // The bridge's own worktree and any an agent made beside it.
            let has_wt = !self.run_worktrees(&dir, &rec).is_empty();
            let artifacts = self.has_build_output(&dir, &rec);
            let terminal = rec.status.is_terminal();
            let gone = terminal && (artifacts || has_wt) && self.merged_or_gone(&dir, &rec);
            if artifacts && (gone || past_keep) {
                self.remove_build_output(&dir, &rec, now);
            }
            // extra/ holds work that is not in the branch: only keep_days counts, never a merge.
            let extra = dir.join(EXTRA_DIR);
            if !rec.status.is_live() && extra.exists() {
                // An empty extra/ needs no warning.
                if !dir_has_entries(&extra) || extra_warned_since(&rec, fin) {
                    if past_keep {
                        self.remove_extra(&dir, &rec, now);
                    }
                } else if age.saturating_add(DAY_MS) >= self.settings.keep_days * DAY_MS {
                    let at = rfc(now);
                    let _ = update_run(&dir, |r| r.cleanup.extra_warned = Some(at.clone()));
                    effects.push(Effect::Push {
                        title: "Run extra/ removed".into(),
                        body: format!("{}: extra/ is removed in about a day", rec.run_id),
                        run_id: rec.run_id.clone(),
                    });
                }
            }
            if has_wt {
                if terminal && (gone || past_keep) {
                    self.remove_worktrees(&dir, &rec, now);
                } else if !terminal
                    && rec.status != RunStatus::AwaitingMerge
                    && age >= PAUSED_KEEP_DAYS * DAY_MS
                {
                    match &rec.cleanup.worktree_warned {
                        None => {
                            let at = rfc(now);
                            let _ =
                                update_run(&dir, |r| r.cleanup.worktree_warned = Some(at.clone()));
                            effects.push(Effect::Push {
                                title: "Run worktree removed".into(),
                                body: format!(
                                    "{} has waited {} days as {}; its worktree is removed at the next cleanup",
                                    rec.run_id,
                                    PAUSED_KEEP_DAYS,
                                    rec.status.label().replace('_', " ")
                                ),
                                run_id: rec.run_id.clone(),
                            });
                        }
                        Some(_) => {
                            self.remove_worktrees(&dir, &rec, now);
                        }
                    }
                }
            }
            if age >= GZIP_AFTER_DAYS * DAY_MS && dir.join(STREAM).is_file() {
                let ok = std::process::Command::new("gzip")
                    .arg("-f")
                    .arg(dir.join(STREAM))
                    .status()
                    .is_ok_and(|s| s.success());
                if ok {
                    let at = rfc(now);
                    let _ = update_run(&dir, |r| r.cleanup.stream_gzipped = Some(at.clone()));
                }
            }
        }
        drop(_gate);
        self.sweep_orphans(now);
        self.docker_step(now, disk::DOCKER_EVERY_MS);
        effects.extend(self.space_pass(now));
        effects
    }

    /// When the runs together exceed `max_total_gb`, or free space is under `min_free_gb`, remove
    /// build output of finished runs oldest first, then worktrees of reported, failed and
    /// cancelled runs oldest first, then `extra/` of runs the cleanup would remove it from now
    /// (past `keep_days`, warned), until both hold. Never a running or queued run, nor a paused
    /// run's worktree, nor `extra/` of a run within `keep_days` of finishing. A worktree whose
    /// work cannot be saved is skipped, never removed; when free space is still under the floor
    /// at the end and such worktrees were kept, the one push saying so is returned.
    pub fn space_pass(&self, now: u64) -> Vec<Effect> {
        let total = sys::tree_bytes(&self.settings.root);
        let relief = self.over_limits(total).then(|| self.relieve_disk(now));
        let _gate = lock(&self.gate);
        self.space_pass_locked(now, total, relief)
    }

    /// Whether the runs hold more than `max_total_gb` or free space is under `min_free_gb`.
    fn over_limits(&self, total: u64) -> bool {
        total > self.settings.max_total_bytes
            || sys::free_bytes(&self.settings.root)
                .is_some_and(|f| f < self.settings.min_free_bytes)
    }

    /// What a space pass frees outside the runs, before any run's build output or worktree:
    /// orphaned build folders in the temp folders (at most every [`SPACE_SWEEP_EVERY_MS`]) and
    /// Docker's leftovers (at most hourly). `(swept, docker)` bytes. Run WITHOUT the gate: `lsof`
    /// and a Docker prune can take minutes, and nothing in them reads or changes run state, so
    /// creating, continuing or cancelling a run never waits on them.
    fn relieve_disk(&self, now: u64) -> (u64, u64) {
        let sweep_due = lock(&self.house)
            .last_sweep_ms
            .is_none_or(|t| now.saturating_sub(t) >= SPACE_SWEEP_EVERY_MS);
        let swept = if sweep_due {
            self.sweep_orphans(now)
        } else {
            0
        };
        let docker = self.docker_step(now, CLEANUP_EVERY_MS);
        (swept, docker)
    }

    /// The space pass under the gate. `total` is what the runs held as the pass began, `relief`
    /// what [`HostRuns::relieve_disk`] freed before the gate was taken (`None`: it did not run).
    fn space_pass_locked(&self, now: u64, total: u64, relief: Option<(u64, u64)>) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut total = total;
        let free = || sys::free_bytes(&self.settings.root);
        let over = |total: u64| {
            total > self.settings.max_total_bytes
                || free().is_some_and(|f| f < self.settings.min_free_bytes)
        };
        let mut freed = 0u64;
        let mut freed_by: FreedBy = Vec::new();
        if over(total) {
            // Outside the runs first (already done, without the gate: [`relieve_disk`]).
            let (swept, docker) = relief.unwrap_or((0, 0));
            freed += swept + docker;
            freed_by.push(("orphan sweep".into(), swept));
            freed_by.push(("Docker".into(), docker));
            let mut finished: Vec<(PathBuf, RunRecord)> = self
                .runs()
                .into_iter()
                .filter(|(_, r)| r.status.is_finished())
                .collect();
            finished.sort_by(|a, b| {
                let fa = a.1.finished_at.as_deref().unwrap_or("");
                let fb = b.1.finished_at.as_deref().unwrap_or("");
                fa.cmp(fb).then(a.1.run_id.cmp(&b.1.run_id))
            });
            let mut build = 0u64;
            for (dir, rec) in &finished {
                if !over(total) {
                    break;
                }
                if self.has_build_output(dir, rec) {
                    let f = self.remove_build_output(dir, rec, now);
                    total = total.saturating_sub(f);
                    freed += f;
                    build += f;
                }
            }
            freed_by.push(("build output".into(), build));
            // A disk-full event is when runs stop mid work: a worktree whose work cannot be
            // saved is kept, and the pass goes on to the next.
            let mut unsaved: Vec<(String, usize)> = Vec::new();
            let mut trees = 0u64;
            for (dir, rec) in &finished {
                if !over(total) {
                    break;
                }
                if rec.status.is_terminal() && !self.run_worktrees(dir, rec).is_empty() {
                    let (f, kept) = self.remove_worktrees(dir, rec, now);
                    total = total.saturating_sub(f);
                    freed += f;
                    trees += f;
                    if !kept.is_empty() {
                        unsaved.push((rec.run_id.clone(), kept.len()));
                    }
                }
            }
            freed_by.push(("worktrees".into(), trees));
            // extra/ last, and only where the cleanup itself would remove it now.
            let mut kept: Vec<String> = Vec::new();
            let mut extras = 0u64;
            for (dir, rec) in &finished {
                if !over(total) {
                    break;
                }
                if rec.status.is_live() || !dir.join(EXTRA_DIR).exists() {
                    continue;
                }
                match self.extra_due(rec, now) {
                    Ok(()) => {
                        let f = self.remove_extra(dir, rec, now);
                        total = total.saturating_sub(f);
                        freed += f;
                        extras += f;
                    }
                    Err(why) => kept.push(format!("{} ({why})", rec.run_id)),
                }
            }
            freed_by.push(("extra/".into(), extras));
            if over(total) && !kept.is_empty() {
                eprintln!(
                    "jesse-bridge: hostrun SPACE PASS still over the limit; kept extra/ of {}: \
                     extra/ goes only keep_days ({}) after a run finishes, after a warning",
                    kept.join(", "),
                    self.settings.keep_days
                );
            }
            eprintln!(
                "jesse-bridge: hostrun SPACE PASS freed {} ({}; runs now hold {})",
                human_bytes(freed),
                freed_by_text(&freed_by),
                human_bytes(total)
            );
            if !unsaved.is_empty() && free().is_some_and(|f| f < self.settings.min_free_bytes) {
                let n: usize = unsaved.iter().map(|(_, k)| k).sum();
                let ids: Vec<&str> = unsaved.iter().map(|(id, _)| id.as_str()).collect();
                let body = format!(
                    "Disk low: {n} run worktrees hold unsaved work and were kept: {}. Freed: {}.",
                    ids.join(", "),
                    freed_by_text(&freed_by)
                );
                eprintln!("jesse-bridge: hostrun SPACE PASS {body}");
                effects.push(Effect::Push {
                    title: "Disk low".into(),
                    body,
                    run_id: ids[0].to_string(),
                });
            }
        }
        let mut h = lock(&self.house);
        h.last_total_bytes = Some(total);
        if freed > 0 || h.last_space_pass.is_none() {
            h.last_space_pass = Some(SpacePass {
                at: rfc(now),
                freed_bytes: freed,
                total_bytes: total,
                free_bytes: free(),
                freed_by,
            });
        }
        effects
    }

    /// At start and daily: repair only what is provably this module's own. A worktree a bare
    /// clone registers whose path is gone is pruned; a run label whose plist is under this
    /// root's `runs/` but whose run directory is gone is booted out; a directory under `runs/`
    /// with no `run.json` is reported, never deleted.
    pub fn reconcile(&self, now: u64) {
        lock(&self.house).last_reconcile_ms = Some(now);
        for repo in git::cloned_repos(&self.settings.root) {
            let bare = git::bare_path(&self.settings.root, &repo);
            if git::registered_worktrees(&bare).iter().any(|p| !p.exists()) {
                match git::prune(&self.settings.root, &repo) {
                    Ok(()) => eprintln!("jesse-bridge: hostrun RECONCILE pruned {repo}"),
                    Err(e) => eprintln!("jesse-bridge: hostrun RECONCILE {repo}: {e}"),
                }
            }
        }
        // A label is this root's only when launchd says its plist is under `<root>/runs/`: a
        // run of another root (an old `root`, a test) is never touched.
        let runs_dir = self.settings.runs_dir();
        let prefix = self.settings.label_prefix.clone();
        for label in self.launcher.loaded_labels(&prefix) {
            let id = &label[prefix.len()..];
            let ours = self
                .launcher
                .plist_of(&label)
                .is_some_and(|p| sys::is_under(&p, &runs_dir));
            if ours && (!valid_run_id(id) || !self.settings.run_dir(id).join(RUN_JSON).is_file()) {
                match self.launcher.bootout(&label) {
                    Ok(()) => eprintln!("jesse-bridge: hostrun RECONCILE booted out {label}"),
                    Err(e) => eprintln!("jesse-bridge: hostrun RECONCILE {label}: {e}"),
                }
            }
        }
        let _gate = lock(&self.gate);
        let (_, orphans) = scan_runs(&self.settings.runs_dir());
        for o in &orphans {
            eprintln!(
                "jesse-bridge: hostrun RECONCILE orphan {}: a run directory with no run.json; kept",
                self.settings.run_dir(o).display()
            );
        }
        lock(&self.house).orphans = orphans;
    }

    // ---- READING ---------------------------------------------------------------------

    /// `GET /jesse/runs`: every run not archived ([`ArchivedMode::Hide`]), live and newest
    /// first by creation; only the archived ones, newest archived first; or all of them.
    /// `counts` covers the whole store in the one scan, whatever the mode: the running,
    /// queued, needs_you and paused tallies as before, and the app's four filters, `needs_me`
    /// (needs_you, interrupted, failed), `moving` (queued, running, paused, reviewing), `finished`
    /// (everything else not archived) and `archived`.
    pub fn list_json_mode(&self, mode: ArchivedMode) -> Value {
        let all: Vec<RunRecord> = self.runs().into_iter().map(|(_, r)| r).collect();
        let (archived, open): (Vec<&RunRecord>, Vec<&RunRecord>) =
            all.iter().partition(|r| r.is_archived());
        // The Studio's tallies are the Studio's runs; a cloud run counts under `counts.cloud`
        // ([`HostRuns::add_cloud`]).
        let studio: Vec<&&RunRecord> = open.iter().filter(|r| !r.is_cloud()).collect();
        let count = |s: RunStatus| studio.iter().filter(|r| r.status == s).count();
        let needs_me = studio.iter().filter(|r| r.status.needs_me()).count();
        let moving = studio.iter().filter(|r| r.status.is_moving()).count();
        let counts = json!({
            "running": count(RunStatus::Running),
            "queued": count(RunStatus::Queued),
            "needs_you": count(RunStatus::NeedsYou),
            "paused": count(RunStatus::Paused),
            "needs_me": needs_me,
            "moving": moving,
            "finished": studio.len() - needs_me - moving,
            "archived": archived.len(),
        });
        let mut runs: Vec<&RunRecord> = match mode {
            ArchivedMode::Hide => open,
            ArchivedMode::Only => archived,
            ArchivedMode::All => all.iter().collect(),
        };
        if mode == ArchivedMode::Only {
            runs.sort_by(|a, b| {
                b.archived_at
                    .cmp(&a.archived_at)
                    .then(b.run_id.cmp(&a.run_id))
            });
        } else {
            runs.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then(b.run_id.cmp(&a.run_id))
            });
        }
        let mut notes = StrandNotes::default();
        let served: Vec<Value> = runs.iter().map(|r| self.served(r, &mut notes)).collect();
        let h = lock(&self.house);
        json!({
            "runs": served,
            "counts": counts,
            "disk": {
                "total_bytes": h.last_total_bytes,
                "free_bytes": sys::free_bytes(&self.settings.root),
                "last_space_pass": h.last_space_pass,
            },
            "orphans": h.orphans,
        })
    }

    /// `GET /jesse/runs` with no `archived`: the list without archived runs.
    pub fn list_json(&self) -> Value {
        self.list_json_mode(ArchivedMode::Hide)
    }

    /// One run as the routes serve it: [`run_json_located`] plus the Work view's `title`,
    /// `last_line` (the last non blank line of its readable log) and `report_line` (the first
    /// line of its newest report). Additive: nothing `run_json` serves changes.
    pub fn served(&self, r: &RunRecord, notes: &mut StrandNotes) -> Value {
        let mut v = run_json_located(r, &self.notes_root);
        let root = &self.notes_root;
        let dir = self.settings.run_dir(&r.run_id);
        let title = work::run_title(
            r,
            |strand, item| notes.line_title(root, strand, item),
            || {
                r.prompt_path
                    .as_deref()
                    .and_then(|p| std::fs::read_to_string(root.join(locate_report(root, p))).ok())
                    .and_then(|src| work::h1_title(&src))
                    .or_else(|| {
                        [PROMPT_MD, SECTION_MD].iter().find_map(|n| {
                            std::fs::read_to_string(dir.join(n))
                                .ok()
                                .and_then(|src| work::h1_title(&src))
                        })
                    })
            },
        );
        let last_line = if valid_run_id(&r.run_id) {
            self.last_lines.get(&r.run_id, &dir)
        } else {
            None
        };
        let report_line = r
            .rounds
            .iter()
            .rev()
            .find_map(|x| x.report_path.as_deref())
            .and_then(|rel| std::fs::read_to_string(root.join(locate_report(root, rel))).ok())
            .or_else(|| std::fs::read_to_string(dir.join(REPORT_MD)).ok())
            .and_then(|src| work::report_line_of(&src));
        if let Some(o) = v.as_object_mut() {
            o.insert("title".into(), json!(title));
            o.insert("last_line".into(), json!(last_line));
            o.insert("report_line".into(), json!(report_line));
        }
        v
    }

    /// [`HostRuns::served`] for one run, outside a list.
    pub fn served_one(&self, r: &RunRecord) -> Value {
        self.served(r, &mut StrandNotes::default())
    }

    /// The readable log of a run, its last `tail` lines.
    pub fn log_lines(&self, run_id: &str, tail: usize) -> Option<Vec<String>> {
        if !valid_run_id(run_id) {
            return None;
        }
        let dir = self.settings.run_dir(run_id);
        if !dir.join(RUN_JSON).is_file() {
            return None;
        }
        Some(stream::tail_readable(
            &stream::read_stream(&dir),
            tail.clamp(1, LOG_MAX),
        ))
    }
}

/// The strand notes one served list has read, by slug, so a list of runs parses each note once.
#[derive(Default)]
pub struct StrandNotes {
    read: HashMap<String, Option<crate::strands::Strand>>,
}

impl StrandNotes {
    /// The title of line `item_id` of `Strands/<slug>.md`, if the note and the line are there.
    pub fn line_title(&mut self, notes_root: &Path, slug: &str, item_id: &str) -> Option<String> {
        let strand = self.read.entry(slug.to_string()).or_insert_with(|| {
            if !crate::strands::is_safe_slug(slug) {
                return None;
            }
            let rel = format!("{STRANDS_DIR}/{slug}.md");
            let src = std::fs::read_to_string(notes_root.join(&rel)).ok()?;
            Some(parse_strand(slug, &src))
        });
        strand
            .as_ref()?
            .items
            .iter()
            .find(|i| i.id == item_id)
            .map(|i| work::line_title(&i.raw))
    }
}

/// A run id names one directory under `runs/` and nothing else.
pub fn valid_run_id(id: &str) -> bool {
    devjob::valid_label_value(id) && !id.contains("..")
}

/// Where a report the run recorded at `rel` lives now, vault relative.
///
/// A report is written to `Inbox/` and its path recorded in `run.json` once. Processing the
/// Inbox then files a read report under `Inbox/archive/`, and the recorded path names a note
/// that is no longer there: the app's Report link opened "doesn't exist on the Studio" for
/// every run whose report had been processed. So the path served is the note's CURRENT one:
/// the recorded path while it exists, else the same file under the folder's `archive/`, else
/// the recorded path unchanged (nothing better is known; the app says it is missing).
pub fn locate_report(notes_root: &Path, rel: &str) -> String {
    if notes_root.join(rel).is_file() {
        return rel.to_string();
    }
    let p = Path::new(rel);
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        let archived = parent.join(crate::strands::ARCHIVE_SEGMENT).join(name);
        if notes_root.join(&archived).is_file() {
            return archived.to_string_lossy().into_owned();
        }
    }
    rel.to_string()
}

/// [`run_json`] with every report path resolved to where the note lives now
/// ([`locate_report`]): what the routes serve.
pub fn run_json_located(r: &RunRecord, notes_root: &Path) -> Value {
    let mut v = run_json(r);
    v["report_paths"] = json!(r
        .rounds
        .iter()
        .filter_map(|x| x.report_path.as_deref())
        .map(|rel| locate_report(notes_root, rel))
        .collect::<Vec<_>>());
    if !r.reviews.is_empty() {
        v["reviews"] = reviews_json(r, Some(notes_root));
    }
    v
}

/// The run's reviews as the routes and tools serve them: each one's number, reviewer, origin,
/// status, the head it read and the base, its note's path (where the note is now, when the notes
/// directory is known), its finding count, why it failed, the round that answers it and any
/// leaks. The findings themselves are in the note. Served only for a run that has a review.
pub fn reviews_json(r: &RunRecord, notes_root: Option<&Path>) -> Value {
    json!(r
        .reviews
        .iter()
        .map(|v| {
            let mut j = json!({
                "n": v.n,
                "reviewer": v.reviewer,
                "reviewer_label": v.reviewer_label,
                "origin": v.origin,
                "status": v.status,
                "head": v.head,
                "base": v.base,
                "path": v.path.as_deref().map(|p| match notes_root {
                    Some(n) => locate_report(n, p),
                    None => p.to_string(),
                }),
                "findings": v.findings.len(),
                "error": v.error,
                "answer_round": v.answer_round,
                "requested_at": v.requested_at,
                "finished_at": v.finished_at,
                "leaks": v.leaks,
            });
            // A retry and the review it retried, and why a failed one could not be retried:
            // only when there is one, so any other review serves what it always has.
            if let Some(o) = j.as_object_mut() {
                if let Some(n) = v.retry_of {
                    o.insert("retry_of".into(), json!(n));
                }
                if let Some(n) = v.retried_by {
                    o.insert("retried_by".into(), json!(n));
                }
                if let Some(w) = &v.no_retry {
                    o.insert("no_retry".into(), json!(w));
                }
            }
            j
        })
        .collect::<Vec<_>>())
}

/// One run for the routes and the tools: `run.json`, `host`, and its report paths.
pub fn run_json(r: &RunRecord) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or_else(|_| json!({}));
    if let Some(o) = v.as_object_mut() {
        // The bridge's own bookkeeping (DJ58): the app has no use for it.
        o.remove("start_turn");
        // Attention is served by devjob_status and devjob_list only.
        o.remove("attention");
        // The land sweep's state (DJ64), as the app and the tools read it: rounds used of the
        // cap, the last verdict and the next check. Absent on a run the sweep never looked at.
        o.remove("landing");
        if let Some(l) = land::landing_json(r) {
            o.insert("landing".into(), l);
        }
        o.insert("host".into(), json!(r.served_host()));
        // A cloud run with no model of its own names the one its Job was given (DJ72).
        if r.model.is_none() && !r.cloud_gemini() {
            if let Some(m) = r.cloud_job_model() {
                o.insert("model".into(), json!(m));
            }
        }
        // A cloud run names its Job, as a cloud row always has.
        if let Some(job) = r.cloud.as_ref().and_then(|c| c.job_name.as_deref()) {
            o.insert("job_name".into(), json!(job));
        }
        o.insert(
            "report_paths".into(),
            json!(r
                .rounds
                .iter()
                .filter_map(|x| x.report_path.clone())
                .collect::<Vec<_>>()),
        );
        // Who authors it ([`author`]): what was asked, who took it (none yet for an `any` run
        // still queued), its model and, for an overflow, what held Claude.
        // Only on a run that asked for an agent or was authored by Codex or Kimi, so a Claude
        // run's JSON is what the app has always decoded.
        if r.cloud_gemini() {
            let (agent, author, model) = r.served_author();
            o.insert("agent".into(), agent);
            o.insert("author".into(), author);
            o.insert("author_model".into(), model);
        } else if r.agent_choice().is_some() || r.author.is_some() {
            o.insert(
                "agent".into(),
                json!(r.agent_choice().unwrap_or(author::AgentChoice::Any)),
            );
            o.insert("author".into(), json!(r.fixed_author()));
            o.insert("author_model".into(), json!(r.author_model()));
        }
        // Who reviews it and why: every run says, a 0.211.0 record as it must have been.
        o.insert("reviewers".into(), json!(r.reviewer_ids()));
        o.insert("reviewers_source".into(), json!(r.source_of_reviewers()));
        // Only once there is one: a run never reviewed serves no `reviews`.
        if !r.reviews.is_empty() {
            o.insert("reviews".into(), reviews_json(r, None));
        }
    }
    v
}

/// Who authors a run, as `devjob_start` answers it: what was asked, who took it (`null` while an
/// `any` run waits), the model, and why it overflowed.
pub fn served_agent(r: &RunRecord) -> Value {
    if r.cloud_gemini() {
        return json!({ "asked": "gemini", "author": "gemini", "model": r.model, "overflow": null });
    }
    json!({
        "asked": r.agent_choice().unwrap_or(author::AgentChoice::Any),
        "author": r.fixed_author(),
        "model": r.author_model(),
        "overflow": r.overflow,
    })
}

/// What the previous round of `rec` reported, when its current round's author is not that
/// round's (DJ57): read from the notes directory, for the cloud Job of a switched round, which
/// starts with nothing of the earlier author's session. `None` otherwise.
pub fn switched_round_report(rec: &RunRecord, notes_root: &Path) -> Option<String> {
    let cur = rec.round()?;
    if cur.n < 2 || cur.author_reason.is_none() {
        return None;
    }
    // The round just before it only, as a Studio round reads `report-r<n-1>.md`: an older
    // round's report is never passed off as the previous one.
    let rel = rec.rounds.iter().rev().nth(1)?.report_path.as_deref()?;
    std::fs::read_to_string(notes_root.join(locate_report(notes_root, rel))).ok()
}

/// What `POST /jesse/runs` answers: the run, its status and why it waits, if it does.
pub fn started_json(s: &StartedRun) -> Value {
    json!({ "run_id": s.run_id, "status": s.status, "waiting_for": s.waiting_for })
}

/// What `GET /jesse/runs/:run_id/log` answers.
pub fn log_json(run_id: &str, lines: Vec<String>) -> Value {
    json!({ "run_id": run_id, "lines": lines })
}

/// The push when a run starts on Codex or Kimi: which agent and model took it, and for an
/// overflow, what held Claude.
pub fn started_on_body(rec: &RunRecord, why: Option<&str>) -> String {
    let model = rec
        .author_model()
        .map(|m| format!(" ({m})"))
        .unwrap_or_default();
    match why {
        Some(w) => format!(
            "{} started on {}{model}: {w}",
            rec.run_id,
            rec.author().label()
        ),
        None => format!("{} started on {}{model}", rec.run_id, rec.author().label()),
    }
}

/// The push when an agent's cloud credential failed (DJ45): which agent, which Secret keys,
/// the Job, and until when no cloud run overflows to it.
pub fn cloud_credential_body(a: author::Author, job: &str, until_ms: u64, now: u64) -> String {
    cloud_credential_body_in(
        a,
        job,
        until_ms,
        now,
        &[CloudPoolInfo::default()],
        crate::devjob::cloud::MAIN_POOL,
    )
}

/// [`cloud_credential_body`] on pool `pool` of `pools` (DJ55): the pool's own Secret. With
/// several pools it names the pool, its namespace and its Secret, and says the agent sits out
/// that pool alone; with one, the words are what they always were.
pub fn cloud_credential_body_in(
    a: author::Author,
    job: &str,
    until_ms: u64,
    now: u64,
    pools: &[CloudPoolInfo],
    pool: &str,
) -> String {
    let info = pools
        .iter()
        .find(|p| p.name == pool)
        .cloned()
        .unwrap_or_else(|| CloudPoolInfo {
            name: pool.to_string(),
            ..CloudPoolInfo::default()
        });
    if pools.len() <= 1 {
        return format!(
            "{}'s cloud credential ({} in Secret {}) is missing or was refused on {job}; no \
             cloud run overflows to {} until {}",
            a.label(),
            author::cloud_credential_keys(a),
            info.secret,
            a.label(),
            local_clock(until_ms, now)
        );
    }
    format!(
        "{}'s cloud credential on pool {} ({} in Secret {} in namespace {}) is missing or was \
         refused on {job}; no run on pool {} overflows to {} until {}",
        a.label(),
        info.name,
        author::cloud_credential_keys(a),
        info.secret,
        info.namespace,
        info.name,
        a.label(),
        local_clock(until_ms, now)
    )
}

/// The report front matter's author lines: `author`, `author-model` and `overflow` for a Codex
/// or Kimi run, nothing for a Claude run, whose report is what it always was. One spelling for
/// a Studio report and a cloud report (DJ45).
pub fn author_front_matter(rec: &RunRecord) -> String {
    let mut s = String::new();
    if let Some(a) = rec.author.filter(|a| *a != author::Author::Claude) {
        s.push_str(&format!("author: {}\n", a.id()));
        if let Some(m) = rec.author_model() {
            s.push_str(&format!("author-model: {m}\n"));
        }
        if let Some(w) = &rec.overflow {
            s.push_str(&format!("overflow: {}\n", w.replace('\n', " ")));
        }
    }
    s
}

/// A cloud report (`text`, its front matter opening with `---`) with the run's author lines
/// ([`author_front_matter`]) after its `run:` line (a continuation's names its own link), where
/// a Studio report has them after its `host:` line. Unchanged for a Claude run, or a report
/// with no `run:` line.
pub fn with_author_front_matter(text: String, rec: &RunRecord) -> String {
    let lines = author_front_matter(rec);
    if lines.is_empty() {
        return text;
    }
    let Some(end) = text.find("\n---\n") else {
        return text;
    };
    let head = &text[..end + 1];
    let Some(at) = head.find("\nrun: ") else {
        return text;
    };
    let Some(eol) = head[at + 1..].find('\n') else {
        return text;
    };
    let cut = at + 1 + eol + 1;
    format!("{}{lines}{}", &text[..cut], &text[cut..])
}

/// The "Runs resumed" push's body: how many held runs are back in the queue, where they start
/// under its usual slot, repository and cost rules.
pub fn resumed_body(n: usize) -> String {
    if n == 1 {
        "1 held run is back in the queue".to_string()
    } else {
        format!("{n} held runs are back in the queue")
    }
}

/// `18:00` in local time, or `Nov 10 18:00` when not today.
pub fn local_clock(ms: u64, now: u64) -> String {
    use chrono::TimeZone;
    let at = chrono::Local.timestamp_millis_opt(ms as i64).single();
    let today = chrono::Local.timestamp_millis_opt(now as i64).single();
    match (at, today) {
        (Some(a), Some(t)) if a.date_naive() == t.date_naive() => a.format("%H:%M").to_string(),
        (Some(a), _) => a.format("%b %-d %H:%M").to_string(),
        _ => rfc(ms),
    }
}

/// `12.3 GB`.
pub fn human_bytes(b: u64) -> String {
    format!("{:.1} GB", b as f64 / GB as f64)
}

// ---- THE STRANDS SNAPSHOT ------------------------------------------------------------------

/// Add the Studio fields to `GET /jesse/strands`: each strand's `runs_active` (its running,
/// needs-you and paused runs), `runs_needs_you` (those of them waiting on Jeremy), and
/// `drafts`, its items each with `studio_runnable` (whether a person's start with no `repo`
/// would be accepted). Additive only.
pub fn annotate_strands(
    value: &mut Value,
    snap: &crate::strands::StrandsSnapshot,
    notes_root: &Path,
    service: Option<&HostRuns>,
    today: &str,
) {
    let Some(list) = value.get_mut("strands").and_then(Value::as_array_mut) else {
        return;
    };
    let runs: Vec<RunRecord> = service
        .map(|s| s.runs().into_iter().map(|(_, r)| r).collect())
        .unwrap_or_default();
    for (v, strand) in list.iter_mut().zip(snap.strands.iter()) {
        let Some(obj) = v.as_object_mut() else {
            continue;
        };
        let active = runs
            .iter()
            .filter(|r| r.strand.as_deref() == Some(strand.slug.as_str()) && r.status.is_active())
            .count();
        obj.insert("runs_active".into(), json!(active as u32));
        let needs_you = runs
            .iter()
            .filter(|r| {
                r.strand.as_deref() == Some(strand.slug.as_str())
                    && matches!(r.status, RunStatus::NeedsYou | RunStatus::AwaitingMerge)
            })
            .count();
        obj.insert("runs_needs_you".into(), json!(needs_you as u32));
        // `studio_runnable`'s check, kept with its reason: `Ok` is the draft's path.
        let runnable = |item: &crate::strands::StrandItem| -> Result<String, String> {
            if service.is_none() {
                return Err("Runs are not enabled on this bridge.".into());
            }
            studio_item_of(
                notes_root,
                &strand.slug,
                item,
                &strand.repos,
                OptIn::Request { repo: None },
            )
            .map(|s| s.prompt_path)
        };
        let drafts: Vec<Value> = strand
            .items
            .iter()
            .map(|i| {
                let check = runnable(i);
                let draft_src = check
                    .as_ref()
                    .ok()
                    .and_then(|p| std::fs::read_to_string(notes_root.join(p)).ok());
                let live = runs.iter().any(|r| {
                    r.step() == Some((strand.slug.as_str(), i.id.as_str())) && r.status.is_live()
                });
                let startable = work::startable(i, &check, draft_src.as_deref(), live);
                json!({
                    "id": i.id,
                    "text": i.text,
                    "section": match i.section {
                        StrandSection::Queue => "queue",
                        StrandSection::Later => "later",
                        StrandSection::Running => "running",
                        StrandSection::Done => "done",
                    },
                    "checked": i.checked,
                    "studio_runnable": check.is_ok(),
                    "title": work::line_title(&i.raw),
                    "startable": startable.is_ok(),
                    "startable_reason": startable.err(),
                })
            })
            .collect();
        obj.insert("drafts".into(), json!(drafts));
        // The board row's three phrases (0.205.0), from the note's own words and its lines'
        // titles and texts, by id.
        let (lines, texts): (Vec<_>, Vec<_>) = strand
            .items
            .iter()
            .filter(|i| !i.id.is_empty())
            .map(|i| {
                (
                    (i.id.clone(), work::line_title(&i.raw)),
                    (i.id.clone(), i.text.clone()),
                )
            })
            .unzip();
        let headline = strand
            .now
            .as_deref()
            .and_then(|n| work::row::headline(n, &lines, today));
        // The first unticked Queue line, named once: Next shows it, and a remark gate gives way
        // to it in the same words.
        let next = strand
            .items
            .iter()
            .find(|i| !i.checked && i.section == StrandSection::Queue)
            .and_then(|i| work::row::next_title(&i.text, &work::line_title(&i.raw), &lines));
        let your_action = strand
            .waiting
            .as_ref()
            .and_then(|w| work::row::your_action(&w.text, &lines, next.as_deref(), &texts));
        obj.insert("headline".into(), json!(headline));
        obj.insert("next_title".into(), json!(next));
        obj.insert("your_action".into(), json!(your_action));
    }
}

// ---- THE ROUTES ----------------------------------------------------------------------

fn service_of(st: &AppState) -> Result<Arc<HostRuns>, ApiError> {
    st.cfg.hostrun.service().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "[hostrun] is not enabled on this bridge".to_string(),
    ))
}

fn guard(st: &AppState, headers: &HeaderMap) -> Result<Arc<HostRuns>, ApiError> {
    check_auth(headers, &st.cfg.token)?;
    if !st.limiter.allow() {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "rate limit exceeded".to_string(),
        ));
    }
    service_of(st)
}

fn refusal(r: Refusal) -> ApiError {
    (r.status(), r.message().to_string())
}

/// `POST /jesse/runs`: a strand item (`strand` and `item_id`), or a draft by its path
/// (`draft`). `repo` names the repository when the draft does not; `local/<name>` is a Studio
/// only one. With none named, a strand that lists no repos runs in `local/<strand slug>` and a
/// loose draft in `local/scratch` ([`HostRuns::create`]).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartBody {
    pub strand: Option<String>,
    pub item_id: Option<String>,
    pub draft: Option<String>,
    pub repo: Option<String>,
    #[serde(default)]
    pub again: bool,
    /// Who reviews the run before it finishes ([`review`]): a registry id, a list of at most
    /// three, or `none`. Absent: the draft's, else `[hostrun] default_reviewers`.
    pub reviewer: Option<review::ReviewerArg>,
    /// `reviewer`'s list spelling; refused beside it.
    pub reviewers: Option<Vec<String>>,
    /// What the reviewer should look at most closely, at most 4 KiB.
    pub review_focus: Option<String>,
}

impl StartBody {
    /// What the body asks for, or why it is not well formed.
    pub fn kind(self) -> Result<StartKind, String> {
        let repo = match self.repo.as_deref().map(str::trim) {
            None => None,
            Some(r) if valid_repo(r) => Some(r.to_string()),
            Some(r) => return Err(format!("repo {r:?} is not owner/name")),
        };
        match (self.strand, self.item_id, self.draft) {
            (Some(strand), Some(item_id), None) => Ok(StartKind::Item {
                strand: strand.trim().to_string(),
                item_id: item_id.trim().to_string(),
                repo,
                scheduled: false,
            }),
            (None, None, Some(draft)) => Ok(StartKind::Draft {
                draft,
                repo,
                item: None,
            }),
            (_, _, Some(_)) => Err("draft goes alone, without strand and item_id".into()),
            _ => Err("pass strand and item_id, or draft".into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyBody {
    pub text: String,
}

/// `POST /jesse/runs/:run_id/review`: `{ reviewer, focus?, auto_reply? }`; `reviewer` is one
/// id or a list of at most three.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewBody {
    /// Absent: `default_reviewers`, each down one replaced by its fallback.
    #[serde(default)]
    pub reviewer: Option<review::ReviewerArg>,
    pub focus: Option<String>,
    pub auto_reply: Option<bool>,
}

/// `POST /jesse/runs/:run_id/close`: an optional `{ "reason": "...", "force": true }`.
/// `force` closes an `awaiting_merge` run, which is refused without it.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CloseBody {
    pub reason: Option<String>,
    #[serde(default)]
    pub force: bool,
}

impl CloseBody {
    /// An empty body is no reason; anything else must be the JSON object.
    pub fn parse(bytes: &[u8]) -> Result<CloseBody, String> {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(CloseBody::default());
        }
        serde_json::from_slice(bytes).map_err(|e| format!("bad body: {e}"))
    }
}

/// `GET /jesse/runs?archived=only|all`.
#[derive(Deserialize, Default)]
pub struct ListQuery {
    pub archived: Option<String>,
}

#[derive(Deserialize)]
pub struct LogQuery {
    pub tail: Option<usize>,
    /// `cloud` for a cloud run ([`cloud`]).
    pub host: Option<String>,
}

/// `?host=` on a per run route: `cloud` names a cloud run ([`cloud`]).
#[derive(Deserialize, Default)]
pub struct HostQuery {
    pub host: Option<String>,
}

/// The cloud host's server, when this bridge has one.
fn cloud_of(st: &AppState) -> Option<Arc<crate::devjob::DevJobs>> {
    cloud::cloud_server(st.cfg.devjob.service())
}

/// The run record a per run route is about: any record when `?host=` is absent or `studio`;
/// with `host=cloud`, only a cloud run's record (a Studio run of the same id is not it).
fn record_for(
    svc: &HostRuns,
    run_id: &str,
    q_host: Option<&str>,
) -> Result<Option<RunRecord>, ApiError> {
    let cloud = cloud::asked_cloud(q_host)?;
    Ok(svc.get(run_id).filter(|r| !cloud || r.is_cloud()))
}

/// Refuse a per run action on a cloud Job no run record owns ([`cloud::refuse_cloud`]). A cloud
/// run with a record is a run: the action goes on to its record, which answers for itself.
async fn refuse_cloud(
    st: &AppState,
    svc: &HostRuns,
    run_id: &str,
    q: &HostQuery,
) -> Result<(), ApiError> {
    if record_for(svc, run_id, q.host.as_deref())?.is_some_and(|r| r.is_cloud()) {
        return Ok(());
    }
    let studio_has = svc.get(run_id).is_some();
    cloud::refuse_cloud(
        run_id,
        q.host.as_deref(),
        studio_has,
        cloud::cloud_has(cloud_of(st), run_id),
    )
    .await
}

/// `GET /jesse/runs`: the Studio's runs and, beside them, the cloud's ([`cloud`]). The cloud is
/// asked while the Studio's store is scanned, and for at most [`cloud::CLOUD_LIST_TIMEOUT`].
pub async fn jesse_runs(
    State(st): State<AppState>,
    Query(q): Query<ListQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    let mode =
        ArchivedMode::parse(q.archived.as_deref()).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let studio = svc.clone();
    let (v, cloud) = tokio::join!(
        tokio::task::spawn_blocking(move || studio.list_json_mode(mode)),
        cloud::list_cloud(cloud_of(&st)),
    );
    let mut v = v.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let v = tokio::task::spawn_blocking(move || {
        svc.add_cloud(&mut v, mode, &cloud);
        v
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(v).into_response())
}

/// `POST /jesse/runs` with `{ strand, item_id, repo?, again? }` or `{ draft, repo?, again? }`.
pub async fn jesse_runs_start(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<StartBody>,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    let again = body.again;
    let reviewer = review::merge_spellings(body.reviewer.clone(), body.reviewers.clone())
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let review_focus = body.review_focus.clone();
    let kind = body.kind().map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let started = svc
        .start(StartRequest {
            kind,
            origin: "app".into(),
            again,
            reviewer,
            review_focus,
            // The app sets no priority yet: the draft's `devjob-priority:`, else `normal`.
            priority: None,
            merge: None,
        })
        .await
        .map_err(refusal)?;
    Ok(Json(started_json(&started)).into_response())
}

/// `GET /jesse/runs/:run_id[?host=cloud]`: a Studio run, else (or with `host=cloud`, only) a
/// cloud run by its run id or Job name.
pub async fn jesse_run(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<HostQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    if let Some(r) = record_for(&svc, &run_id, q.host.as_deref())? {
        let mut v = svc.served_one(&r);
        // A run on the cloud: what its Job is doing now, when kc1 answers in time.
        if let Some(job) = r.cloud.as_ref().and_then(|c| c.job_name.clone()) {
            if r.status == RunStatus::Running {
                if let Ok(Some((_, run))) = cloud::cloud_detail(cloud_of(&st), &job).await {
                    v["waiting_for"] = json!(run.waiting_reason);
                    v["last_line"] = json!(work::last_line_of(&run.log_tail));
                    v["elapsed_secs"] = json!(run.elapsed_secs);
                }
            }
        }
        return Ok(Json(v).into_response());
    }
    let (v, run) =
        cloud::cloud_lookup_answer(&run_id, cloud::cloud_detail(cloud_of(&st), &run_id).await)?;
    let (v, title) = tokio::task::spawn_blocking(move || {
        let t = svc.cloud_title(&mut StrandNotes::default(), &v);
        (v, t)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(cloud::cloud_detail_json(&v, &run, title)).into_response())
}

/// `GET /jesse/runs/:run_id/log?tail=N[&host=cloud]`: a Studio run's readable log, else (or
/// with `host=cloud`, only) the last lines of a cloud run's.
pub async fn jesse_run_log(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<LogQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    let tail = q.tail.unwrap_or(LOG_DEFAULT);
    let record = record_for(&svc, &run_id, q.host.as_deref())?;
    // A cloud run's log is its current Job's; with no Job yet it has none.
    let key = match &record {
        Some(r) if r.is_cloud() => match r.cloud.as_ref().and_then(|c| c.job_name.clone()) {
            Some(job) => job,
            None => return Ok(Json(log_json(&run_id, Vec::new())).into_response()),
        },
        Some(_) => {
            let id = run_id.clone();
            let lines = tokio::task::spawn_blocking(move || svc.log_lines(&id, tail))
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            return Ok(Json(log_json(&run_id, lines.unwrap_or_default())).into_response());
        }
        None => run_id.clone(),
    };
    let server = cloud_of(&st);
    let (v, run) =
        cloud::cloud_lookup_answer(&run_id, cloud::cloud_detail(server.clone(), &key).await)?;
    let kept = server.and_then(|c| c.kept_tail(&v.name));
    let lines = cloud::cloud_log_lines(kept, &run, tail.clamp(1, LOG_MAX));
    Ok(Json(log_json(&run_id, lines)).into_response())
}

/// `POST /jesse/runs/:run_id/reply` with `{ text }`.
pub async fn jesse_run_reply(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<HostQuery>,
    headers: HeaderMap,
    Json(body): Json<ReplyBody>,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    refuse_cloud(&st, &svc, &run_id, &q).await?;
    let out = svc
        .reply_full_and_pump(&run_id, &body.text)
        .await
        .map_err(refusal)?;
    // A reply held for the run's review (or queued as a message) says so, as the tool does.
    let mut v = svc.served_one(&out.record);
    if let (Some(d), Some(o)) = (out.delivery(), v.as_object_mut()) {
        o.insert("delivery".into(), json!(d));
    }
    Ok(Json(v).into_response())
}

/// `POST /jesse/runs/:run_id/review` with `{ reviewer, focus?, auto_reply? }`: a review of a
/// finished run by any registry model, read only ([`HostRuns::request_review`]).
pub async fn jesse_run_review(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<HostQuery>,
    headers: HeaderMap,
    Json(body): Json<ReviewBody>,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    refuse_cloud(&st, &svc, &run_id, &q).await?;
    let r = svc
        .request_review_and_start(
            &run_id,
            body.reviewer
                .unwrap_or_else(|| review::ReviewerArg::One(String::new())),
            body.focus,
            body.auto_reply.unwrap_or(true),
        )
        .await
        .map_err(refusal)?;
    Ok(Json(svc.served_one(&r)).into_response())
}

/// `POST /jesse/runs/:run_id/cancel`.
pub async fn jesse_run_cancel(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<HostQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    refuse_cloud(&st, &svc, &run_id, &q).await?;
    let r = svc.cancel_and_wake(&run_id).await.map_err(refusal)?;
    Ok(Json(svc.served_one(&r)).into_response())
}

/// `POST /jesse/runs/:run_id/close` with an optional `{ reason }`.
pub async fn jesse_run_close(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<HostQuery>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    refuse_cloud(&st, &svc, &run_id, &q).await?;
    let body = CloseBody::parse(&body).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let r = svc
        .close_blocking(&run_id, body.reason, body.force)
        .await
        .map_err(refusal)?;
    Ok(Json(run_json(&r)).into_response())
}

/// `POST /jesse/runs/:run_id/archive?force=true`: `force` archives an `awaiting_merge` run.
#[derive(Deserialize, Default)]
pub struct ArchiveQuery {
    pub host: Option<String>,
    #[serde(default)]
    pub force: bool,
}

/// `POST /jesse/runs/:run_id/archive`: the run as the routes serve it, now archived. 409 for
/// a queued, running or paused run, and for an `awaiting_merge` one without `?force=true`.
pub async fn jesse_run_archive(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<ArchiveQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    let host = HostQuery { host: q.host };
    refuse_cloud(&st, &svc, &run_id, &host).await?;
    let r = svc
        .archive_blocking(&run_id, true, q.force)
        .await
        .map_err(refusal)?;
    Ok(Json(svc.served_one(&r)).into_response())
}

/// `POST /jesse/runs/:run_id/unarchive`: the run as the routes serve it, back in the list.
pub async fn jesse_run_unarchive(
    State(st): State<AppState>,
    UrlPath(run_id): UrlPath<String>,
    Query(q): Query<HostQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let svc = guard(&st, &headers)?;
    refuse_cloud(&st, &svc, &run_id, &q).await?;
    let r = svc
        .archive_blocking(&run_id, false, false)
        .await
        .map_err(refusal)?;
    Ok(Json(svc.served_one(&r)).into_response())
}

#[cfg(test)]
mod tests;
