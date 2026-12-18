//! **ALERTS START STUDIO RUNS** (`alerts`) — Alertmanager's webhook, one fix run per new
//! firing alert.
//!
//! ---- WHAT IT DOES ----------------------------------------------------------------
//!
//! `POST /alerts/alertmanager` takes Alertmanager's webhook JSON (version 4), checks its bearer
//! token, answers `200` at once and handles the alerts after answering ([`AlertService::handle`]).
//! Each new firing alert at or above `min_severity` starts one Studio run through the same
//! launcher `devjob_start` uses ([`HostRuns::start`](crate::hostrun::HostRuns::start)): a free
//! prompt rendered from `alerts/run-prompt.md`, `branch_slug` `alert-<alertname>-<hash>`, no
//! strand. The run's Inbox report and push are the launcher's own.
//!
//! ---- WHAT HOLDS IT BACK ----------------------------------------------------------------
//!
//! One key per alert: its name and its identifying labels ([`IDENTIFYING_LABELS`]). For a key:
//! no run while its last run is live (queued, running, waiting on Jeremy); no run within
//! `cooldown_minutes` of the last; a key that fired [`RECURRING_FIRES`] times in 7 days gets a
//! `recurring` run even inside the cooldown, once a day at most. Over `max_runs_per_day` (UTC)
//! the alert is recorded, not started, and one push says the cap was hit. A repeated
//! notification of an alert already handled (the same `startsAt`) is not a new firing.
//!
//! The ledger is `<state dir>/alert-ledger.json`, so a restart does not reset any of it.
//!
//! ---- WHAT IT NEVER DOES -------------------------------------------------------------------
//!
//! It never starts a run for a resolved alert: a resolution of a key whose run is still queued
//! is added to that run's prompt instead. It never cancels a run. The token is read once from
//! `token_file` and never written to a log, a prompt or a report. Off unless `[alerts]` says
//! `enabled = true` and names a `token_file`; off, the route answers 404.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Serialize;

use crate::devjob::Notifier;
use crate::hostrun::{rfc, HostRuns, Priority, RunStatus, StartKind, StartRequest};
use crate::*;

#[cfg(test)]
mod tests;

// ---- CONSTANTS -----------------------------------------------------------------------

/// The route.
pub const ROUTE: &str = "/alerts/alertmanager";
pub const DEFAULT_COOLDOWN_MINUTES: u64 = 360;
pub const DEFAULT_MAX_RUNS_PER_DAY: u32 = 12;
pub const DEFAULT_REPO: &str = "jeremyandrews/k3s";
/// The ledger, in the state directory.
pub const LEDGER_FILE: &str = "alert-ledger.json";
/// With `dry_run`, where each prompt that would have started a run is written instead.
pub const DRY_RUN_DIR: &str = "alert-dry-runs";
/// The labels that, with the alert's name, say which thing is alerting.
pub const IDENTIFYING_LABELS: [&str; 5] = ["instance", "name", "namespace", "pod", "cluster"];
/// A key that fired this many times within [`RECURRING_WINDOW_MS`] is recurring.
pub const RECURRING_FIRES: usize = 3;
pub const RECURRING_WINDOW_MS: u64 = 7 * DAY_MS;
/// A recurring run inside the cooldown, at most once in this long per key.
pub const RECURRING_EVERY_MS: u64 = DAY_MS;
/// Events kept per key, newest last.
pub const HISTORY_KEEP: usize = 20;
/// Days of run counts kept.
pub const DAYS_KEEP: usize = 14;
/// A key not seen in this long, with no firing left in the window, leaves the ledger.
pub const KEY_KEEP_MS: u64 = 30 * DAY_MS;
/// The push when the daily cap is hit.
pub const CAP_TITLE: &str = "Alert runs capped";
/// The run's prompt, rendered by [`render_prompt`].
pub const PROMPT_TEMPLATE: &str = include_str!("alerts/run-prompt.md");
/// What a run's record says started it.
pub const ORIGIN: &str = "alert";
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// Alertmanager's `endsAt` for an alert that has not ended.
const ZERO_TIME: &str = "0001-01-01T00:00:00Z";

// ---- CONFIG ------------------------------------------------------------------------------

/// The `[alerts]` table as written. Every field optional, so a partial table reaches
/// [`AlertsConfig::from_toml`] rather than failing the parse of the whole overlay file.
#[derive(Deserialize, Debug, Default, Clone)]
pub struct AlertsToml {
    pub enabled: Option<bool>,
    /// A file holding the bearer token Alertmanager sends: mode `0600`, the bridge's own user.
    pub token_file: Option<String>,
    pub cooldown_minutes: Option<u64>,
    pub max_runs_per_day: Option<u32>,
    /// `warning` (the default) or `critical`. `info` and `none` never start a run.
    pub min_severity: Option<String>,
    /// The repository config fixes go to, and the run's own checkout.
    pub repo: Option<String>,
    /// Alert names that never start a run.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Write each prompt under `<state dir>/alert-dry-runs/` instead of starting a run.
    pub dry_run: Option<bool>,
}

/// How bad an alert says it is, by its `severity` label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    None,
    Info,
    Warning,
    Critical,
}

impl Severity {
    /// The label as Alertmanager carries it. No label reads as `warning`: an alert someone
    /// wrote without one is still an alert. A name this does not know reads as `warning` too.
    pub fn of_label(label: Option<&str>) -> Severity {
        match label.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("none") => Severity::None,
            Some("info") | Some("informational") | Some("debug") => Severity::Info,
            Some("critical") | Some("error") | Some("page") | Some("high") | Some("emergency") => {
                Severity::Critical
            }
            _ => Severity::Warning,
        }
    }

    /// `min_severity`: `warning` or `critical`. `info` and `none` are refused, because they
    /// never start a run.
    pub fn parse_min(s: &str) -> Result<Severity, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "warning" => Ok(Severity::Warning),
            "critical" => Ok(Severity::Critical),
            other => Err(format!(
                "`min_severity` {other:?} is not warning or critical (info and none never start a run)"
            )),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Severity::None => "none",
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Critical => "critical",
        }
    }

    /// The run's queue priority: `high` for critical, `normal` otherwise.
    pub fn priority(self) -> Priority {
        if self == Severity::Critical {
            Priority::High
        } else {
            Priority::Normal
        }
    }
}

/// What decides whether an alert starts a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub cooldown_ms: u64,
    pub max_runs_per_day: u32,
    pub min_severity: Severity,
    pub repo: String,
    pub ignore: Vec<String>,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            cooldown_ms: DEFAULT_COOLDOWN_MINUTES * 60 * 1000,
            max_runs_per_day: DEFAULT_MAX_RUNS_PER_DAY,
            min_severity: Severity::Warning,
            repo: DEFAULT_REPO.to_string(),
            ignore: Vec::new(),
        }
    }
}

/// Where the running service is, once `main` has built it.
#[derive(Clone, Default)]
pub struct AlertSlot(pub Arc<OnceLock<Arc<AlertService>>>);

impl std::fmt::Debug for AlertSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AlertSlot(running: {})", self.0.get().is_some())
    }
}

impl AlertSlot {
    pub fn get(&self) -> Option<Arc<AlertService>> {
        self.0.get().cloned()
    }
}

/// An `[alerts]` table that passed every check.
#[derive(Clone, Debug)]
pub struct AlertSettings {
    /// The token, from `token_file`. Its `Debug` prints a marker, never the value.
    pub token: HouseToken,
    pub token_file: PathBuf,
    pub policy: Policy,
    pub dry_run: bool,
    /// `<state dir>/alert-ledger.json`.
    pub ledger_path: PathBuf,
    /// `<state dir>/alert-dry-runs`.
    pub dry_run_dir: PathBuf,
    pub service: AlertSlot,
}

/// What the deployment's `[alerts]` table amounts to.
#[derive(Clone, Debug, Default)]
pub enum AlertsConfig {
    /// No table, `enabled` not true, or no `token_file`: the route answers 404.
    #[default]
    Off,
    Ready(AlertSettings),
    /// Present, enabled and wrong: the startup gate refuses to boot ([`validate_alerts`]).
    Refused(String),
}

impl AlertsConfig {
    /// Resolve the table. `state_dir` holds the ledger; `uid` must own the token file.
    pub fn from_toml(t: Option<AlertsToml>, state_dir: Option<&str>, uid: u32) -> AlertsConfig {
        let Some(t) = t else {
            return AlertsConfig::Off;
        };
        if t.enabled != Some(true) {
            return AlertsConfig::Off;
        }
        let Some(token_file) = t
            .token_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
        else {
            eprintln!(
                "jesse-bridge: [alerts] is enabled but names no token_file: {ROUTE} stays off"
            );
            return AlertsConfig::Off;
        };
        let mut problems = Vec::new();
        let token = match read_token_file(&token_file, uid) {
            Ok(t) => Some(t),
            Err(e) => {
                problems.push(e);
                None
            }
        };
        let state_dir = state_dir.map(str::trim).filter(|s| !s.is_empty());
        if state_dir.is_none() {
            problems.push("there is no state directory to keep the alert ledger in".to_string());
        }
        let repo = t
            .repo
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_REPO)
            .to_string();
        if !crate::devjob::valid_repo(&repo) || crate::devjob::is_local_repo(&repo) {
            problems.push(format!("`repo` {repo:?} is not a GitHub owner/name"));
        }
        let min_severity = match t.min_severity.as_deref() {
            None => Severity::Warning,
            Some(s) => match Severity::parse_min(s) {
                Ok(s) => s,
                Err(e) => {
                    problems.push(e);
                    Severity::Warning
                }
            },
        };
        match (token, state_dir) {
            (Some(token), Some(dir)) if problems.is_empty() => {
                let dir = PathBuf::from(dir);
                AlertsConfig::Ready(AlertSettings {
                    token,
                    token_file,
                    policy: Policy {
                        cooldown_ms: t.cooldown_minutes.unwrap_or(DEFAULT_COOLDOWN_MINUTES)
                            * 60
                            * 1000,
                        max_runs_per_day: t.max_runs_per_day.unwrap_or(DEFAULT_MAX_RUNS_PER_DAY),
                        min_severity,
                        repo,
                        ignore: t
                            .ignore
                            .iter()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect(),
                    },
                    dry_run: t.dry_run.unwrap_or(false),
                    ledger_path: dir.join(LEDGER_FILE),
                    dry_run_dir: dir.join(DRY_RUN_DIR),
                    service: AlertSlot::default(),
                })
            }
            _ => AlertsConfig::Refused(problems.join("; ")),
        }
    }

    pub fn ready(&self) -> Option<&AlertSettings> {
        match self {
            AlertsConfig::Ready(s) => Some(s),
            AlertsConfig::Off | AlertsConfig::Refused(_) => None,
        }
    }
}

/// The startup gate's view of `[alerts]`: a refused table stops the bridge by name, and so does
/// an enabled one that could start runs with no Studio runs to start them on.
pub fn validate_alerts(cfg: &Config) -> Vec<ConfigError> {
    let message = match &cfg.alerts {
        AlertsConfig::Refused(why) => format!(
            "the [alerts] table is enabled but unusable: {why}. Fix it in jesse.local.toml, or \
             set enabled = false."
        ),
        AlertsConfig::Ready(s) if !s.dry_run && !cfg.hostrun.enabled => {
            "[alerts] is enabled, but [hostrun] is not: alert runs are Studio runs. Enable \
             [hostrun], set dry_run = true, or set enabled = false."
                .to_string()
        }
        _ => return Vec::new(),
    };
    vec![ConfigError {
        model: None,
        message,
    }]
}

/// The bridge's own effective uid: who must own the token file.
pub fn current_euid() -> u32 {
    // SAFETY: `geteuid` takes no arguments, cannot fail, and touches no memory of ours.
    unsafe { libc::geteuid() }
}

// ---- THE WEBHOOK -------------------------------------------------------------------------

/// Alertmanager's webhook body, version 4.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Webhook {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub group_key: String,
    #[serde(default)]
    pub truncated_alerts: u64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub receiver: String,
    #[serde(default)]
    pub group_labels: BTreeMap<String, String>,
    #[serde(default)]
    pub common_labels: BTreeMap<String, String>,
    #[serde(default)]
    pub common_annotations: BTreeMap<String, String>,
    #[serde(default, rename = "externalURL")]
    pub external_url: String,
    #[serde(default)]
    pub alerts: Vec<Alert>,
}

/// One alert of a webhook.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Alert {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub annotations: BTreeMap<String, String>,
    #[serde(default)]
    pub starts_at: String,
    #[serde(default)]
    pub ends_at: String,
    #[serde(default, rename = "generatorURL")]
    pub generator_url: String,
    #[serde(default)]
    pub fingerprint: String,
}

impl Alert {
    pub fn name(&self) -> Option<&str> {
        self.labels
            .get("alertname")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
    }

    pub fn is_firing(&self) -> bool {
        self.status.eq_ignore_ascii_case("firing")
    }

    pub fn is_resolved(&self) -> bool {
        self.status.eq_ignore_ascii_case("resolved")
    }

    pub fn severity(&self) -> Severity {
        Severity::of_label(self.labels.get("severity").map(String::as_str))
    }

    /// `endsAt`, when the alert has one: Alertmanager sends the zero time for none.
    pub fn ended(&self) -> Option<&str> {
        let e = self.ends_at.trim();
        (!e.is_empty() && e != ZERO_TIME && !e.starts_with("0001-")).then_some(e)
    }
}

/// Parse a webhook body. A `version` other than `4` is refused; one with none is taken.
pub fn parse_webhook(body: &[u8]) -> Result<Webhook, String> {
    let hook: Webhook =
        serde_json::from_slice(body).map_err(|e| format!("not an Alertmanager webhook: {e}"))?;
    if !hook.version.is_empty() && hook.version != "4" {
        return Err(format!(
            "webhook version {:?} is not supported; this route takes version 4",
            hook.version
        ));
    }
    Ok(hook)
}

/// Which cluster sent the alert: its `cluster` label, else the webhook's common one, else the
/// host of Alertmanager's external URL.
pub fn cluster_of(hook: &Webhook, alert: &Alert) -> String {
    if let Some(c) = alert
        .labels
        .get("cluster")
        .or_else(|| hook.common_labels.get("cluster"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return c.to_string();
    }
    let url = hook.external_url.trim();
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        "an unnamed cluster".to_string()
    } else {
        host.to_string()
    }
}

/// The dedup key: the alert's name and its identifying labels, in [`IDENTIFYING_LABELS`]
/// order, `Name{instance="…",name="…"}`.
pub fn dedup_key(alert: &Alert) -> String {
    let name = alert.name().unwrap_or("");
    let parts: Vec<String> = IDENTIFYING_LABELS
        .iter()
        .filter_map(|l| {
            alert
                .labels
                .get(*l)
                .filter(|v| !v.is_empty())
                .map(|v| format!("{l}={v:?}"))
        })
        .collect();
    format!("{name}{{{}}}", parts.join(","))
}

/// Eight hex digits of the key's FNV-1a hash: stable across restarts and builds.
pub fn short_hash(key: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")[..8].to_string()
}

/// `alert-<alertname in kebab case>-<short hash>`, a valid `branch_slug`.
pub fn branch_slug(alertname: &str, key: &str) -> String {
    let mut kebab = String::new();
    let mut prev: Option<char> = None;
    for c in alertname.chars() {
        if c.is_ascii_alphanumeric() {
            let boundary = c.is_ascii_uppercase()
                && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit());
            if boundary && !kebab.ends_with('-') {
                kebab.push('-');
            }
            kebab.push(c.to_ascii_lowercase());
        } else if !kebab.is_empty() && !kebab.ends_with('-') {
            kebab.push('-');
        }
        prev = Some(c);
    }
    let hash = short_hash(key);
    // `alert-` and `-<hash>` around it, within the slug limit.
    let room = crate::devjob::MAX_SLUG_CHARS - "alert-".len() - 1 - hash.len();
    let kebab: String = kebab.chars().take(room).collect();
    let kebab = kebab.trim_matches('-');
    if kebab.is_empty() {
        format!("alert-{hash}")
    } else {
        format!("alert-{kebab}-{hash}")
    }
}

// ---- THE PROMPT -----------------------------------------------------------------------

/// What the prompt says beyond the webhook itself.
#[derive(Debug, Clone)]
pub struct PromptFacts<'a> {
    pub cluster: &'a str,
    pub key: &'a str,
    pub repo: &'a str,
    pub recurring: bool,
    pub fires_7d: usize,
    pub received_at: &'a str,
}

/// `{{name}}` in `template`, each replaced once from `values`; what a value holds is never read
/// as a placeholder. An unknown name is left as it is.
pub fn fill(template: &str, values: &BTreeMap<&str, String>) -> String {
    let mut out = String::with_capacity(template.len() + 1024);
    let mut rest = template;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find("}}") {
            Some(j) if values.contains_key(&after[..j]) => {
                out.push_str(&values[&after[..j]]);
                rest = &after[j + 2..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn bullets(map: &BTreeMap<String, String>) -> String {
    if map.is_empty() {
        return "- (none)".to_string();
    }
    map.iter()
        .map(|(k, v)| format!("- `{k}`: {}", one_line(v)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A value on one line: line breaks become spaces, so a label cannot start a heading.
fn one_line(v: &str) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn or_none(v: Option<&String>, none: &str) -> String {
    v.map(|s| one_line(s))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| none.to_string())
}

/// The run's prompt for one alert, from [`PROMPT_TEMPLATE`].
pub fn render_prompt(hook: &Webhook, alert: &Alert, facts: &PromptFacts) -> String {
    let a = &alert.annotations;
    let runbook = match (a.get("runbook_url"), a.get("runbook")) {
        (Some(u), Some(t)) => format!("{} ({})", one_line(t), one_line(u)),
        (Some(u), None) => one_line(u),
        (None, Some(t)) => one_line(t),
        (None, None) => "none given".to_string(),
    };
    let mut v: BTreeMap<&str, String> = BTreeMap::new();
    v.insert("alertname", alert.name().unwrap_or("(unnamed)").to_string());
    v.insert("severity", alert.severity().label().to_string());
    v.insert(
        "status",
        if alert.status.is_empty() {
            "unknown".to_string()
        } else {
            alert.status.clone()
        },
    );
    v.insert(
        "recurring",
        if facts.recurring {
            format!(
                " (recurring: this key fired {} times in the last 7 days, so look for why it \
                 keeps coming back, not only why it fired now)",
                facts.fires_7d
            )
        } else {
            String::new()
        },
    );
    v.insert("cluster", facts.cluster.to_string());
    v.insert(
        "external_url",
        or_none(Some(&hook.external_url), "with no external URL"),
    );
    v.insert("receiver", or_none(Some(&hook.receiver), "unnamed"));
    v.insert("starts_at", or_none(Some(&alert.starts_at), "not given"));
    v.insert(
        "ends_at",
        match alert.ended() {
            Some(e) if alert.is_resolved() => format!("{e} (resolved)"),
            Some(e) => format!("{e} (Alertmanager's expected end if it is not sent again)"),
            None => "not yet: still firing".to_string(),
        },
    );
    v.insert(
        "generator_url",
        or_none(Some(&alert.generator_url), "not given"),
    );
    v.insert("key", facts.key.to_string());
    v.insert("fires_7d", facts.fires_7d.to_string());
    v.insert("received_at", facts.received_at.to_string());
    v.insert("summary", or_none(a.get("summary"), "none given"));
    v.insert("description", or_none(a.get("description"), "none given"));
    v.insert("runbook", runbook);
    v.insert("labels", bullets(&alert.labels));
    v.insert("annotations", bullets(&alert.annotations));
    v.insert("repo", facts.repo.to_string());
    fill(PROMPT_TEMPLATE, &v)
}

/// What a queued run's prompt gains when its alert resolves before it starts.
pub fn resolution_note(ended_at: &str, now: u64) -> String {
    format!(
        "\n### Update: the alert resolved\n\nAlertmanager reported this alert resolved at {ended_at} \
         (received {}), before this run started. Still find and fix its root cause, as The change \
         says.\n",
        rfc(now)
    )
}

// ---- THE LEDGER -------------------------------------------------------------------------

/// Everything the dedup, the cooldown and the cap remember. One JSON file.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct Ledger {
    #[serde(default)]
    pub keys: BTreeMap<String, KeyEntry>,
    /// Per UTC day (`YYYY-MM-DD`).
    #[serde(default)]
    pub days: BTreeMap<String, DayCount>,
}

/// One firing of a key: Alertmanager's `startsAt` and when the bridge first saw it.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct Fire {
    pub starts_at: String,
    pub seen_at_ms: u64,
    /// A run was started for it, or it was held back by a live run or the cooldown. A firing
    /// the cap held back, or whose start failed, is not handled: its next notification is
    /// looked at again.
    #[serde(default)]
    pub handled: bool,
}

/// One thing that happened to a key, for the person reading the ledger.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct Event {
    pub at: String,
    pub status: String,
    pub starts_at: String,
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct KeyEntry {
    pub alertname: String,
    #[serde(default)]
    pub fires: Vec<Fire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_recurring_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_resolved_at: Option<String>,
    #[serde(default)]
    pub last_seen_ms: u64,
    #[serde(default)]
    pub history: Vec<Event>,
}

impl KeyEntry {
    /// Firings seen within [`RECURRING_WINDOW_MS`] of `now`.
    pub fn fires_within(&self, now: u64) -> usize {
        self.fires
            .iter()
            .filter(|f| f.seen_at_ms + RECURRING_WINDOW_MS > now)
            .count()
    }

    fn note(&mut self, ev: Event) {
        self.history.push(ev);
        let over = self.history.len().saturating_sub(HISTORY_KEEP);
        self.history.drain(..over);
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct DayCount {
    pub runs: u32,
    /// Alerts the cap held back that day.
    #[serde(default)]
    pub capped: u32,
    /// The one "cap hit" push was sent that day.
    #[serde(default)]
    pub cap_pushed: bool,
}

/// `YYYY-MM-DD` in UTC.
pub fn utc_day(ms: u64) -> String {
    rfc(ms).chars().take(10).collect()
}

impl Ledger {
    /// The ledger at `path`; none is empty. One that cannot be parsed is kept beside it as
    /// `.corrupt-<ms>` and an empty one is used, so a bad file never stops the intake.
    pub fn load(path: &Path, now: u64) -> Ledger {
        match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(l) => l,
                Err(e) => {
                    let aside = path.with_extension(format!("json.corrupt-{now}"));
                    let _ = std::fs::rename(path, &aside);
                    eprintln!(
                        "jesse-bridge: alerts: the ledger {} could not be read ({e}); kept as {} \
                         and started empty",
                        path.display(),
                        aside.display()
                    );
                    Ledger::default()
                }
            },
            Err(_) => Ledger::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)
    }

    /// Drop what no longer decides anything: firings older than the window, days beyond
    /// [`DAYS_KEEP`], and keys quiet for [`KEY_KEEP_MS`].
    pub fn prune(&mut self, now: u64) {
        for e in self.keys.values_mut() {
            e.fires.retain(|f| f.seen_at_ms + RECURRING_WINDOW_MS > now);
        }
        self.keys
            .retain(|_, e| e.last_seen_ms + KEY_KEEP_MS > now || !e.fires.is_empty());
        let over = self.days.len().saturating_sub(DAYS_KEEP);
        let old: Vec<String> = self.days.keys().take(over).cloned().collect();
        for d in old {
            self.days.remove(&d);
        }
    }
}

// ---- THE DECISION -----------------------------------------------------------------------

/// What one firing alert gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Start a run.
    Start { recurring: bool },
    /// The same firing was already handled.
    Repeat,
    /// The key's last run is still live.
    Live(String),
    /// The key's last run started within the cooldown.
    Cooldown,
}

/// The decision for one firing of `entry`, before the cap: `already_handled` when this firing
/// was handled before, `live` the key's last run when it is still live. `entry` already counts
/// this firing.
pub fn decide(
    entry: &KeyEntry,
    already_handled: bool,
    live: Option<&str>,
    policy: &Policy,
    now: u64,
) -> Decision {
    if already_handled {
        return Decision::Repeat;
    }
    if let Some(run) = live {
        return Decision::Live(run.to_string());
    }
    let recurring = entry.fires_within(now) >= RECURRING_FIRES;
    let cooling = entry
        .last_run_at_ms
        .is_some_and(|t| now < t.saturating_add(policy.cooldown_ms));
    if !cooling {
        return Decision::Start { recurring };
    }
    let recurring_due = entry
        .last_recurring_at_ms
        .is_none_or(|t| now >= t.saturating_add(RECURRING_EVERY_MS));
    if recurring && recurring_due {
        Decision::Start { recurring: true }
    } else {
        Decision::Cooldown
    }
}

// ---- STARTING A RUN -------------------------------------------------------------------------

/// One run to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSpec {
    pub repo: String,
    pub prompt: String,
    pub slug: String,
    pub priority: Priority,
}

/// A run as the ledger needs to know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunState {
    pub status: String,
    /// Queued, running, waiting on Jeremy, paused or being reviewed.
    pub live: bool,
    /// Queued with its prompt not yet rendered: a resolution can still be added to it.
    pub queued: bool,
}

/// What starts and looks up runs: the Studio's launcher in the bridge, a recorder in tests.
pub trait RunLauncher: Send + Sync {
    fn start(&self, spec: RunSpec) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;
    fn state(&self, run_id: &str) -> Option<RunState>;
    /// Add `note` to a run that has not started; `Ok(false)` when it has.
    fn add_to_prompt(&self, run_id: &str, note: &str) -> Result<bool, String>;
}

/// The Studio's launcher: the same [`HostRuns::start`] `devjob_start` with `host: "studio"`
/// goes through, as a free prompt with no strand.
pub struct StudioLauncher(pub Arc<HostRuns>);

impl RunLauncher for StudioLauncher {
    fn start(&self, spec: RunSpec) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        let runs = self.0.clone();
        Box::pin(async move {
            runs.start(StartRequest {
                kind: StartKind::Free {
                    repo: spec.repo,
                    prompt: spec.prompt,
                    slug: spec.slug,
                    model: None,
                    item: None,
                },
                origin: ORIGIN.to_string(),
                again: false,
                reviewer: None,
                review_focus: None,
                priority: Some(spec.priority),
                // The prompt merges a config fix once CI is green; the review round says when.
                merge: Some(true),
            })
            .await
            .map(|s| s.run_id)
            .map_err(|r| r.message().to_string())
        })
    }

    fn state(&self, run_id: &str) -> Option<RunState> {
        self.0.get(run_id).map(|r| RunState {
            status: r.status.label().to_string(),
            live: r.status.is_live(),
            queued: r.status == RunStatus::Queued,
        })
    }

    fn add_to_prompt(&self, run_id: &str, note: &str) -> Result<bool, String> {
        self.0.add_to_queued_prompt(run_id, note)
    }
}

/// `dry_run`: each prompt is written to `<dir>/<slug>.md` and no run starts. A dry run is never
/// live, so only the cooldown and the cap hold the next one back.
pub struct DryRunLauncher {
    pub dir: PathBuf,
}

impl DryRunLauncher {
    fn path_of(&self, run_id: &str) -> Option<PathBuf> {
        let name = run_id.strip_prefix("dry-")?;
        crate::devjob::valid_slug(name).then(|| self.dir.join(format!("{name}.md")))
    }
}

impl RunLauncher for DryRunLauncher {
    fn start(&self, spec: RunSpec) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        let dir = self.dir.clone();
        Box::pin(async move {
            let name = (1..1000)
                .map(|n| {
                    if n == 1 {
                        spec.slug.clone()
                    } else {
                        format!("{}-{n}", spec.slug)
                    }
                })
                .find(|n| !dir.join(format!("{n}.md")).exists())
                .ok_or("no free dry run name")?;
            let text = format!(
                "<!-- dry run: repo {} priority {} branch_slug {} -->\n{}",
                spec.repo,
                spec.priority.label(),
                spec.slug,
                spec.prompt
            );
            write_atomic(&dir.join(format!("{name}.md")), text.as_bytes())
                .map_err(|e| format!("could not write the dry run: {e}"))?;
            Ok(format!("dry-{name}"))
        })
    }

    fn state(&self, _run_id: &str) -> Option<RunState> {
        None
    }

    fn add_to_prompt(&self, run_id: &str, note: &str) -> Result<bool, String> {
        let Some(path) = self.path_of(run_id) else {
            return Ok(false);
        };
        let Ok(mut text) = std::fs::read_to_string(&path) else {
            return Ok(false);
        };
        text.push_str(note);
        write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())?;
        Ok(true)
    }
}

// ---- THE SERVICE ---------------------------------------------------------------------------

/// What happened to one alert of a webhook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub key: String,
    pub decision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

/// The intake: decides, starts, records. One webhook at a time.
pub struct AlertService {
    pub policy: Policy,
    pub ledger_path: PathBuf,
    launcher: Arc<dyn RunLauncher>,
    notifier: Option<Arc<dyn Notifier>>,
    gate: tokio::sync::Mutex<()>,
}

impl AlertService {
    pub fn new(
        policy: Policy,
        ledger_path: PathBuf,
        launcher: Arc<dyn RunLauncher>,
        notifier: Option<Arc<dyn Notifier>>,
    ) -> AlertService {
        AlertService {
            policy,
            ledger_path,
            launcher,
            notifier,
            gate: tokio::sync::Mutex::new(()),
        }
    }

    /// The service for a ready `[alerts]` table: the Studio's launcher, or with `dry_run` the
    /// dry run writer.
    pub fn for_settings(
        s: &AlertSettings,
        runs: Option<Arc<HostRuns>>,
        notifier: Option<Arc<dyn Notifier>>,
    ) -> Option<AlertService> {
        let launcher: Arc<dyn RunLauncher> = if s.dry_run {
            Arc::new(DryRunLauncher {
                dir: s.dry_run_dir.clone(),
            })
        } else {
            Arc::new(StudioLauncher(runs?))
        };
        Some(AlertService::new(
            s.policy.clone(),
            s.ledger_path.clone(),
            launcher,
            notifier,
        ))
    }

    /// Handle every alert of `hook` at `now`, and save the ledger after each.
    pub async fn handle(&self, hook: Webhook, now: u64) -> Vec<Outcome> {
        let _gate = self.gate.lock().await;
        let mut ledger = Ledger::load(&self.ledger_path, now);
        let mut outcomes = Vec::new();
        for alert in &hook.alerts {
            let o = self.one(&mut ledger, &hook, alert, now).await;
            eprintln!(
                "jesse-bridge: alerts {} {}: {}{}",
                alert.status,
                o.key,
                o.decision,
                o.run_id
                    .as_deref()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default()
            );
            ledger.prune(now);
            if let Err(e) = ledger.save(&self.ledger_path) {
                eprintln!(
                    "jesse-bridge: alerts: the ledger {} was not saved: {e}",
                    self.ledger_path.display()
                );
            }
            outcomes.push(o);
        }
        outcomes
    }

    async fn one(&self, ledger: &mut Ledger, hook: &Webhook, alert: &Alert, now: u64) -> Outcome {
        let key = dedup_key(alert);
        let outcome = |decision: &str, run_id: Option<String>| Outcome {
            key: key.clone(),
            decision: decision.to_string(),
            run_id,
        };
        let Some(name) = alert.name().map(str::to_string) else {
            return outcome("skipped: no alertname", None);
        };
        let starts_at = alert.starts_at.trim().to_string();
        let event = |decision: String, run_id: Option<String>| Event {
            at: rfc(now),
            status: alert.status.clone(),
            starts_at: starts_at.clone(),
            decision,
            run_id,
        };

        // A RESOLUTION never starts a run. A queued run of the key hears of it.
        if alert.is_resolved() {
            let Some(entry) = ledger.keys.get_mut(&key) else {
                return outcome("resolved: no run of this key", None);
            };
            entry.last_seen_ms = now;
            let ended = alert.ended().unwrap_or("an unknown time").to_string();
            entry.last_resolved_at = Some(ended.clone());
            let run = entry.last_run_id.clone();
            let noted = match run.as_deref() {
                // A run the launcher knows and that is past its queue has its prompt already.
                Some(r) if self.launcher.state(r).is_none_or(|s| s.queued) => {
                    match self
                        .launcher
                        .add_to_prompt(r, &resolution_note(&ended, now))
                    {
                        Ok(true) => true,
                        Ok(false) => false,
                        Err(e) => {
                            eprintln!(
                                "jesse-bridge: alerts {key}: the resolution was not added to {r}: {e}"
                            );
                            false
                        }
                    }
                }
                _ => false,
            };
            let decision = if noted {
                "resolved: added to the queued run's prompt"
            } else {
                "resolved: no queued run"
            };
            entry.note(event(decision.to_string(), run.clone().filter(|_| noted)));
            return outcome(decision, run.filter(|_| noted));
        }
        if !alert.is_firing() {
            return outcome("skipped: status is neither firing nor resolved", None);
        }
        if self.policy.ignore.iter().any(|i| i == &name) {
            return outcome("ignored by name", None);
        }
        let severity = alert.severity();
        if severity < Severity::Warning || severity < self.policy.min_severity {
            return outcome(&format!("below min_severity ({})", severity.label()), None);
        }

        let entry = ledger.keys.entry(key.clone()).or_default();
        entry.alertname = name.clone();
        entry.last_seen_ms = now;
        let already = entry.fires.iter().position(|f| f.starts_at == starts_at);
        let handled = already.is_some_and(|i| entry.fires[i].handled);
        if already.is_none() {
            entry.fires.push(Fire {
                starts_at: starts_at.clone(),
                seen_at_ms: now,
                handled: false,
            });
        }
        let fire_at = already.unwrap_or(entry.fires.len() - 1);
        let live = entry
            .last_run_id
            .as_deref()
            .filter(|r| self.launcher.state(r).is_some_and(|s| s.live))
            .map(str::to_string);
        let decision = decide(entry, handled, live.as_deref(), &self.policy, now);
        let recurring = match decision {
            Decision::Repeat => return outcome("repeat of a handled firing", None),
            Decision::Live(run) => {
                entry.fires[fire_at].handled = true;
                let d = "held: the key's run is still live".to_string();
                entry.note(event(d.clone(), Some(run.clone())));
                return outcome(&d, Some(run));
            }
            Decision::Cooldown => {
                entry.fires[fire_at].handled = true;
                let d = "held: within the cooldown".to_string();
                entry.note(event(d.clone(), None));
                return outcome(&d, None);
            }
            Decision::Start { recurring } => recurring,
        };
        let fires_7d = entry.fires_within(now);

        // THE DAILY CAP: recorded, not started, and one push a day says so.
        let day = utc_day(now);
        let count = ledger.days.entry(day.clone()).or_default();
        if count.runs >= self.policy.max_runs_per_day {
            count.capped += 1;
            let push = !std::mem::replace(&mut count.cap_pushed, true);
            let (runs, capped) = (count.runs, count.capped);
            let entry = ledger.keys.get_mut(&key).expect("entered above");
            let d = format!("capped: {runs} runs today, max_runs_per_day is reached");
            entry.note(event(d.clone(), None));
            if push {
                self.push(
                    CAP_TITLE.to_string(),
                    format!(
                        "{runs} alert runs started today (UTC {day}), the most max_runs_per_day \
                         allows. {name} was recorded, not started; so will be any other alert \
                         until tomorrow. {capped} held back so far."
                    ),
                )
                .await;
            }
            return outcome(&d, None);
        }

        let cluster = cluster_of(hook, alert);
        let prompt = render_prompt(
            hook,
            alert,
            &PromptFacts {
                cluster: &cluster,
                key: &key,
                repo: &self.policy.repo,
                recurring,
                fires_7d,
                received_at: &rfc(now),
            },
        );
        let spec = RunSpec {
            repo: self.policy.repo.clone(),
            prompt,
            slug: branch_slug(&name, &key),
            priority: severity.priority(),
        };
        let started = self.launcher.start(spec).await;
        let entry = ledger.keys.get_mut(&key).expect("entered above");
        match started {
            Ok(run_id) => {
                entry.fires[fire_at].handled = true;
                entry.last_run_at_ms = Some(now);
                entry.last_run_id = Some(run_id.clone());
                if recurring {
                    entry.last_recurring_at_ms = Some(now);
                }
                let d = if recurring {
                    "started (recurring)"
                } else {
                    "started"
                };
                entry.note(event(d.to_string(), Some(run_id.clone())));
                ledger.days.entry(day).or_default().runs += 1;
                outcome(d, Some(run_id))
            }
            Err(e) => {
                let d = format!("not started: {e}");
                entry.note(event(d.clone(), None));
                outcome(&d, None)
            }
        }
    }

    async fn push(&self, title: String, body: String) {
        match &self.notifier {
            Some(n) => n.notify(title, body, String::new()).await,
            None => eprintln!("jesse-bridge: alerts PUSH {title}: {body} (no notifier)"),
        }
    }
}

// ---- THE ROUTE -----------------------------------------------------------------------------

/// `POST /alerts/alertmanager`. 404 while `[alerts]` is off, 401 without the token, 400 for a
/// body that is not a version 4 webhook; otherwise 200 at once, and the alerts are handled
/// after the answer.
pub async fn alerts_alertmanager(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let Some(s) = st.cfg.alerts.ready() else {
        return Err((StatusCode::NOT_FOUND, "Not Found".to_string()));
    };
    check_auth(&headers, s.token.expose())?;
    let hook = parse_webhook(&body).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let Some(svc) = s.service.get() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "the alert intake is not running".to_string(),
        ));
    };
    let n = hook.alerts.len();
    tokio::spawn(async move {
        svc.handle(hook, crate::hostrun::now_ms()).await;
    });
    Ok(Json(json!({ "accepted": n })).into_response())
}
