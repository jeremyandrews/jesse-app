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
    pub(super) land_cap: bool,
    status: RunStatus,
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
        // A capped pull request keeps its alert through later rounds. A later
        // round that stops again replaces the cap line with its own question.
        let held = self.attention.clone().filter(|a| a.land_cap);
        if held.is_some() && (self.cap().is_some() || !settles_without_merge_wait(self.status)) {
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
                let detail = if detail.is_empty()
                    || serde_json::from_str::<Value>(detail)
                        .is_ok_and(|v| v.is_object() || v.is_array())
                {
                    "The worker stopped without a readable error"
                } else {
                    detail
                };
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
            .or_else(|| url.and_then(|u| pull_request_url(&u)))
            .or_else(|| pull_request_url(report))
            .or_else(|| self.landing.as_ref().map(|l| l.url.clone()))
            .and_then(|u| pull_request_url(&u));
        if let Some(u) = &pull_request_url {
            reason = reason.replace(u, "the pull request");
        }
        reason = work::plain_text(&reason);
        if reason.starts_with(['{', '[']) && serde_json::from_str::<Value>(&reason).is_ok() {
            reason = self.status.outcome().to_string();
        }
        if !self.branch.is_empty() && self.branch.contains(['/', '-']) {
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
        let previous = self.attention.as_ref();
        let (pull_request_url, checked_at) = match &held {
            Some(a) => (a.pull_request_url.clone(), a.checked_at.clone()),
            None => (pull_request_url, cap.and_then(|l| l.checked_at.clone())),
        };
        self.attention = Some(Attention {
            status: self.status,
            reason,
            since: previous.map_or(since, |a| a.since.clone()),
            pull_request_url,
            // A new question is alerted at once.
            last_push_at: previous
                .filter(|_| held.is_none())
                .and_then(|a| a.last_push_at.clone()),
            cadence_at: previous.and_then(|a| a.cadence_at.clone()),
            land_cap: cap.is_some() || held.is_some(),
            checked_at,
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
    let rows = ordered(runs.iter());
    Value::Array(
        rows.into_iter()
            .map(|(r, a)| {
                json!({
                    "run_id": r.run_id,
                    "item_id": r.item_id,
                    "title": title(r),
                    "status": r.status,
                    "reason": a.reason,
                    "since": a.since,
                    "age_ms": now.saturating_sub(ms_of(&a.since).unwrap_or(now)),
                    "host": r.served_host(),
                    "priority": r.priority,
                    "pull_request_url": a.pull_request_url,
                    "round_live": live(r),
                    "last_push_at": a.last_push_at
                })
            })
            .collect(),
    )
}

fn clipped(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

enum Reminder {
    First,
    Digest,
    /// Only the runs that became stuck since the last push.
    Fresh(HashSet<String>),
}

fn push(rows: &[(&RunRecord, &Attention)], now: u64, kind: Reminder) -> Effect {
    let heading = match kind {
        Reminder::First | Reminder::Fresh(_) => "Run stuck",
        Reminder::Digest => "Stuck runs",
    };
    let run_id = rows[0].0.run_id.clone();
    // Reserve room for the badge. Measure the encoded payload, including escaping.
    let fits = |body: &str| devjob::build_devjob_payload(heading, body, &run_id).len() <= 4050;
    let render = |limit| {
        rows.iter()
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
                    clipped(&title(r), limit),
                    r.run_id,
                    clipped(&a.reason, limit)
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
            .join("\n")
    };
    let mut body = render(500);
    for limit in [180, 100, 60, 32, 16] {
        if fits(&body) {
            break;
        }
        body = render(limit);
    }
    // Even the ids and links alone can exceed the transport limit.
    if !fits(&body) {
        let mut lines: Vec<_> = body.lines().collect();
        loop {
            lines.pop();
            let shorter = format!(
                "{}\n{} more in devjob_list",
                lines.join("\n"),
                rows.len() - lines.len()
            );
            if fits(&shorter) || lines.is_empty() {
                body = shorter;
                break;
            }
        }
    }
    Effect::Push {
        title: heading.into(),
        body,
        run_id,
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
) -> Option<Reminder> {
    for (_, r) in runs.iter_mut() {
        if r.status == RunStatus::Closed || r.is_archived() || settled.contains(&r.run_id) {
            r.attention = None;
            continue;
        }
        // A requested review may restore the question unchanged. Only a
        // reply or a hand off that queues a round clears it.
        if r.status == RunStatus::Reviewing
            && !r.attention.as_ref().is_some_and(|a| a.land_cap)
            && r.reviews.last().is_some_and(|v| {
                v.origin == review::ORIGIN_REQUEST
                    && v.prior_status.is_some_and(settles_without_merge_wait)
            })
        {
            continue;
        }
        // An older bridge may have capped this run before it had attention.
        // Wait for the first forge read before including it in a push.
        if r.attention.is_none()
            && r.status == RunStatus::NeedsYou
            && r.cap().is_some_and(|l| !states.contains_key(&l.url))
        {
            continue;
        }
        if r.attention.as_ref().is_none_or(|a| a.status != r.status) {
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
    let mut fresh = HashSet::new();
    for (_, r) in runs.iter_mut() {
        if let Some(a) = &mut r.attention {
            if due {
                a.last_push_at = Some(rfc(now));
                a.cadence_at = a.last_push_at.clone();
            } else {
                // A newly stuck run is alerted at once without moving the shared clock.
                a.cadence_at = last.map(rfc);
                if a.last_push_at.is_none() {
                    a.last_push_at = Some(rfc(now));
                    fresh.insert(r.run_id.clone());
                }
            }
        }
    }
    if !due {
        return (!fresh.is_empty()).then_some(Reminder::Fresh(fresh));
    }
    Some(if last.is_none() {
        Reminder::First
    } else {
        Reminder::Digest
    })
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
        let reminder = decide(&mut runs, states, &settled, &reports, now, hourly);
        let mut written = Vec::new();
        for ((dir, r), (old, landing)) in runs.into_iter().zip(previous) {
            if r.attention == old && r.landing == landing {
                continue;
            }
            let mut applied = false;
            if let Ok(saved) = update_run(&dir, |cur| {
                if cur.status == r.status
                    && cur.rounds.len() == r.rounds.len()
                    && cur.attention == old
                    && cur.landing == landing
                {
                    cur.attention = r.attention;
                    cur.landing = r.landing;
                    applied = cur.attention.is_some();
                }
            }) {
                if applied {
                    written.push(saved);
                }
            } else {
                eprintln!("jesse-bridge: could not persist attention for {}", r.run_id);
            }
        }
        drop(_gate);
        let kind = reminder?;
        let rows = ordered(written.iter().filter(|r| match &kind {
            Reminder::Fresh(ids) => ids.contains(&r.run_id),
            _ => true,
        }));
        (!rows.is_empty()).then(|| push(&rows, now, kind))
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
