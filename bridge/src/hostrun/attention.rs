//! One shared reminder clock, carried by the unresolved runs themselves.
use super::*;

pub const ATTENTION_PUSH_EVERY_MS: u64 = 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attention {
    pub reason: String,
    pub since: String,
    pub pull_request_url: Option<String>,
    pub last_push_at: Option<String>,
    // A later arrival inherits the deadline even if the first run clears before it.
    cadence_at: Option<String>,
    land_cap: bool,
    checked_at: Option<String>,
}

fn title(r: &RunRecord) -> String {
    let plain = work::plain_text(r.item_text.as_deref().unwrap_or_default());
    let text = plain.trim_start_matches(['#', '>', ' ']);
    let end = text
        .char_indices()
        .find(|(i, c)| matches!(c, '.' | '!' | '?') && text[i + 1..].starts_with(' '))
        .map_or(text.len(), |(i, _)| i + 1);
    let s: String = text[..end].chars().take(180).collect();
    let slug = r.branch.rsplit('/').next().unwrap_or_default();
    if s.is_empty()
        || s == r.run_id
        || s == r.branch
        || s == slug
        || r.item_id.as_ref() == Some(&s)
        || (!s.contains(' ') && s.contains('-'))
    {
        format!("Work in {}", r.repo)
    } else {
        s
    }
}

impl RunRecord {
    pub(super) fn clear_answered(&mut self) {
        if !self.attention.as_ref().is_some_and(|a| a.land_cap) {
            self.attention = None;
        }
    }

    fn cap(&self) -> Option<&Landing> {
        self.landing
            .as_ref()
            .filter(|l| l.capped_at_round == Some(self.rounds.len() as u32) && l.ended.is_none())
    }

    pub(super) fn note_attention(&mut self, now: u64, report: &str, url: Option<String>) {
        if self.attention.as_ref().is_some_and(|a| a.land_cap) {
            return;
        }
        let cap = self.cap();
        let line = work::report_line_of(report).unwrap_or_default();
        let mut reason = match self.status {
            RunStatus::Running if self.stalled_since.is_some() => "No recent activity".to_string(),
            RunStatus::NeedsYou => cap.and_then(|l| l.stopped.clone()).unwrap_or(line),
            RunStatus::Failed | RunStatus::Interrupted => {
                let detail = self
                    .error
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        if self.status == RunStatus::Interrupted {
                            "Runner stopped without an exit. Reply to resume it."
                        } else {
                            &line
                        }
                    });
                let saved =
                    if self.saved_refs.is_empty() && !report.contains("Its work is saved on ") {
                        "no saved snapshot recorded"
                    } else {
                        "work saved"
                    };
                format!("{} · {detail} · {saved}", self.status.label())
            }
            _ => return,
        };
        let pull_request_url = cap
            .map(|l| l.url.clone())
            .or(url)
            .or_else(|| pull_request_url(report))
            .or_else(|| self.landing.as_ref().map(|l| l.url.clone()));
        if let Some(u) = &pull_request_url {
            reason = reason.replace(u, "the pull request");
        }
        reason = work::plain_text(&reason);
        if reason.starts_with(['{', '[']) && serde_json::from_str::<Value>(&reason).is_ok() {
            reason = self.status.outcome().to_string();
        }
        if !self.branch.is_empty() {
            reason = reason.replace(&self.branch, "the run branch");
        }
        if reason.is_empty() {
            reason = "Waiting for your reply".into();
        }
        let since = cap
            .and_then(|l| l.checked_at.clone())
            .or_else(|| self.stalled_since.clone())
            .or_else(|| {
                (self.status != RunStatus::NeedsYou || report.is_empty())
                    .then(|| self.finished_at.clone())
                    .flatten()
            })
            .unwrap_or_else(|| rfc(now));
        self.attention = Some(Attention {
            reason,
            since,
            pull_request_url,
            last_push_at: None,
            cadence_at: None,
            land_cap: cap.is_some(),
            checked_at: cap.and_then(|l| l.checked_at.clone()),
        });
    }
}

fn ordered<'a>(runs: impl Iterator<Item = &'a RunRecord>) -> Vec<(&'a RunRecord, &'a Attention)> {
    let mut rows: Vec<_> = runs
        .filter_map(|r| Some((r, r.attention.as_ref()?)))
        .collect();
    rows.sort_by_key(|(r, a)| {
        (
            std::cmp::Reverse(r.priority.max(Priority::Normal)),
            &a.since,
            &r.run_id,
        )
    });
    rows
}

fn live(r: &RunRecord) -> bool {
    matches!(
        r.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::Reviewing
    )
}

pub fn stuck(runs: &[RunRecord], now: u64) -> Value {
    Value::Array(ordered(runs.iter()).into_iter().map(|(r,a)|json!({
        "run_id":r.run_id,"item_id":r.item_id,"title":title(r),"status":r.status,
        "reason":a.reason,"since":a.since,"age_ms":now.saturating_sub(ms_of(&a.since).unwrap_or(now)),
        "host":r.served_host(),"priority":r.priority,"pull_request_url":a.pull_request_url,
        "round_live":live(r),"last_push_at":a.last_push_at
    })).collect())
}

fn push(rows: &[(&RunRecord, &Attention)], now: u64, first: bool) -> Effect {
    let body = rows
        .iter()
        .map(|(r, a)| {
            let minutes = now.saturating_sub(ms_of(&a.since).unwrap_or(now)) / 60_000;
            let age = match minutes {
                0 => "just now".into(),
                1..60 => format!("{minutes}m"),
                _ => format!("{}h", minutes / 60),
            };
            let work = if live(r) {
                format!("round {}", r.status.label())
            } else {
                "no round running".into()
            };
            let mut line = format!(
                "{} ({}) · {} · {age} · {work}",
                title(r),
                r.run_id,
                a.reason
            );
            if r.priority != Priority::Normal {
                line.push_str(&format!(" · {}", r.priority.label()));
            }
            if r.is_cloud() || rows.len() > 1 {
                line.push_str(&format!(" · {}", r.served_host()));
            }
            if let Some(url) = &a.pull_request_url {
                line.push_str(&format!(" · {url}"));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n");
    Effect::Push {
        title: if first { "Run stuck" } else { "Stuck runs" }.into(),
        body,
        run_id: rows[0].0.run_id.clone(),
    }
}

type States = HashMap<String, Option<PrState>>;

/// Decide on a snapshot. A failed read leaves the pull request open. Only a
/// watcher pass with refreshed states may send an hourly reminder.
fn decide(
    runs: &mut [(PathBuf, RunRecord)],
    states: &States,
    settled: &HashSet<String>,
    reports: &HashMap<String, String>,
    now: u64,
    hourly: bool,
) -> Option<Effect> {
    for (_, r) in runs.iter_mut() {
        if r.status == RunStatus::Closed || r.is_archived() || settled.contains(&r.run_id) {
            r.attention = None;
            continue;
        }
        if r.attention.is_none() {
            let ended_cap = r.status == RunStatus::NeedsYou
                && r.landing.as_ref().is_some_and(|l| {
                    l.capped_at_round == Some(r.rounds.len() as u32) && l.ended.is_some()
                });
            if !ended_cap {
                r.note_attention(
                    now,
                    reports
                        .get(&r.run_id)
                        .map(String::as_str)
                        .unwrap_or_default(),
                    None,
                );
            }
        }
        let Some(a) = &mut r.attention else { continue };
        if a.land_cap {
            if let Some(state) = a.pull_request_url.as_ref().and_then(|u| states.get(u)) {
                a.checked_at = Some(rfc(now));
                if matches!(state, Some(PrState::Merged | PrState::Closed)) {
                    if let Some(l) = r
                        .landing
                        .as_mut()
                        .filter(|l| Some(&l.url) == a.pull_request_url.as_ref())
                    {
                        l.ended = Some(
                            if *state == Some(PrState::Merged) {
                                "merged"
                            } else {
                                "closed without merging"
                            }
                            .into(),
                        );
                    }
                    r.attention = None;
                }
            }
        } else if !settles_without_merge_wait(r.status)
            && !(r.status == RunStatus::Running && r.stalled_since.is_some())
        {
            r.attention = None;
        }
    }
    let last = runs
        .iter()
        .filter_map(|(_, r)| ms_opt(&r.attention.as_ref()?.cadence_at))
        .max();
    let due = last.is_none_or(|t| hourly && now.saturating_sub(t) >= ATTENTION_PUSH_EVERY_MS);
    for (_, r) in runs.iter_mut() {
        if let Some(a) = &mut r.attention {
            if due {
                a.last_push_at = Some(rfc(now));
                a.cadence_at = a.last_push_at.clone();
            } else {
                a.cadence_at = last.map(rfc);
            }
        }
    }
    let rows = ordered(runs.iter().map(|(_, r)| r));
    (due && !rows.is_empty()).then(|| push(&rows, now, last.is_none()))
}

impl HostRuns {
    pub(super) fn reconcile_attention(
        &self,
        now: u64,
        states: &States,
        hourly: bool,
    ) -> Option<Effect> {
        let _gate = lock(&self.gate);
        let mut runs = self.runs();
        let mut settled = HashSet::new();
        let mut previous = Vec::new();
        let mut reports = HashMap::new();
        for i in 0..runs.len() {
            let (_, r) = &runs[i];
            previous.push((r.attention.clone(), r.landing.clone()));
            if r.attention.is_none()
                && !settles_without_merge_wait(r.status)
                && r.stalled_since.is_none()
            {
                continue;
            }
            if r.is_archived()
                || r.status == RunStatus::Closed
                || self.item_settlement(&runs, i).is_some()
                || reports_archived(&self.notes_root, r)
            {
                settled.insert(r.run_id.clone());
                continue;
            }
            if r.attention.is_none() {
                let report = r
                    .round()
                    .and_then(|x| x.report_path.as_ref())
                    .and_then(|p| std::fs::read_to_string(self.notes_root.join(p)).ok())
                    .unwrap_or_default();
                reports.insert(r.run_id.clone(), report);
            }
        }
        let effect = decide(&mut runs, states, &settled, &reports, now, hourly);
        let mut written = false;
        for ((dir, r), (old, landing)) in runs.into_iter().zip(previous) {
            if r.attention == old && r.landing == landing {
                continue;
            }
            let mut applied = false;
            if update_run(&dir, |cur| {
                if cur.status == r.status
                    && cur.rounds.len() == r.rounds.len()
                    && cur.attention == old
                    && cur.landing == landing
                {
                    cur.attention = r.attention;
                    cur.landing = r.landing;
                    applied = cur.attention.is_some();
                }
            })
            .is_ok()
            {
                written |= applied;
            }
        }
        effect.filter(|_| written)
    }

    pub(super) async fn alert_now(&self, now: u64) {
        if let Some(e) = self.reconcile_attention(now, &States::new(), false) {
            self.send_effects(vec![e]).await;
        }
    }

    pub(super) async fn start_attention(self: &Arc<Self>, now: u64) {
        let this = self.clone();
        let urls = tokio::task::spawn_blocking(move || {
            let runs = this.runs();
            let last = runs
                .iter()
                .filter_map(|(_, r)| ms_opt(&r.attention.as_ref()?.cadence_at))
                .max();
            let due = last.is_some_and(|t| now.saturating_sub(t) >= ATTENTION_PUSH_EVERY_MS);
            runs.iter()
                .filter_map(|(_, r)| {
                    if let Some(a) = r.attention.as_ref().filter(|a| a.land_cap) {
                        return (due
                            || ms_opt(&a.checked_at)
                                .is_none_or(|t| now.saturating_sub(t) >= LAND_CHECK_EVERY_MS))
                        .then(|| a.pull_request_url.clone())
                        .flatten();
                    }
                    (r.status == RunStatus::NeedsYou)
                        .then(|| r.cap().map(|l| l.url.clone()))
                        .flatten()
                })
                .collect::<HashSet<_>>()
        })
        .await
        .unwrap_or_default();
        let this = self.clone();
        let local = urls.is_empty();
        let check = async move {
            let mut tasks = tokio::task::JoinSet::new();
            for url in urls {
                let forge = this.forge.clone();
                tasks.spawn_blocking(move || {
                    let state = forge.pull_landing(&url).ok().map(|p| p.state);
                    (url, state)
                });
            }
            let mut states = States::new();
            while let Some(res) = tasks.join_next().await {
                if let Ok((url, state)) = res {
                    states.insert(url, state);
                }
            }
            let svc = this.clone();
            if let Ok(Some(e)) =
                tokio::task::spawn_blocking(move || svc.reconcile_attention(now, &states, true))
                    .await
            {
                this.send_effects(vec![e]).await;
            }
        };
        if local {
            check.await;
            return;
        }
        let mut task = lock(&self.attention_check);
        if task.as_ref().is_none_or(|t| t.is_finished()) {
            *task = Some(tokio::spawn(check));
        }
    }
}
