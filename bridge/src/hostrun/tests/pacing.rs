//! Pacing (DJ43): no new start on a Claude account whose five hour or seven day window is
//! nearly used, until its reset. The usage reader is faked ([`FakeUsage`]); the queue, the
//! records and the pushes are real. No test sleeps: every clock is a value the test passes.

use super::review::{answer, commit, reviewed, settle, FakeReviewer};
use super::*;
use crate::hostrun::pace::*;
use crate::quota::{QuotaScopeId, QuotaSnapshot, QuotaSource, QuotaWindow};

/// One account's usage, scripted: what `latest` shows, what the next request answers, and how
/// many requests were made.
#[derive(Default)]
struct FakeUsage {
    latest: Mutex<Option<QuotaSnapshot>>,
    /// The next request's answer: a five hour percentage, or `None` to fail.
    answer: Mutex<Option<f64>>,
    /// The reset the answer names.
    reset_ms: Mutex<u64>,
    requests: Mutex<u32>,
    /// While set, a request waits for this before it answers: a usage request still out.
    gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

impl FakeUsage {
    fn new() -> Arc<FakeUsage> {
        Arc::new(FakeUsage::default())
    }
    /// What `latest` shows: `pct` of the five hour window, read at `fetched_at`, resetting at
    /// `reset`.
    fn show(&self, pct: f64, reset: u64, fetched_at: u64) {
        *lock(&self.latest) = Some(snapshot(pct, reset, fetched_at));
    }
    /// What the next request answers.
    fn answer(&self, pct: Option<f64>, reset: u64) {
        *lock(&self.answer) = pct;
        *lock(&self.reset_ms) = reset;
    }
    fn requests(&self) -> u32 {
        *lock(&self.requests)
    }
}

impl UsageReader for FakeUsage {
    fn latest(&self) -> Option<QuotaSnapshot> {
        lock(&self.latest).clone()
    }
    fn refresh(
        &self,
        now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<QuotaSnapshot, String>> + Send + '_>> {
        *lock(&self.requests) += 1;
        let gate = lock(&self.gate).clone();
        Box::pin(async move {
            if let Some(g) = gate {
                g.notified().await;
            }
            match *lock(&self.answer) {
                Some(pct) => {
                    let s = snapshot(pct, *lock(&self.reset_ms), now_ms);
                    *lock(&self.latest) = Some(s.clone());
                    Ok(s)
                }
                None => Err("usage check rate limited, trying again later".to_string()),
            }
        })
    }
}

/// A Claude snapshot: `five` percent of the five hour window, resetting at `reset`; the seven
/// day window low.
fn snapshot(five: f64, reset: u64, fetched_at: u64) -> QuotaSnapshot {
    let mut s = QuotaSnapshot::new(
        QuotaScopeId::ClaudeSubscription,
        fetched_at as i64,
        QuotaSource::Fetched,
    );
    s.windows = vec![
        QuotaWindow {
            id: FIVE_HOUR.into(),
            label: "5 hour".into(),
            used_percent: five,
            resets_at_ms: Some(reset as i64),
            status: None,
        },
        QuotaWindow {
            id: SEVEN_DAY.into(),
            label: "7 day".into(),
            used_percent: 10.0,
            resets_at_ms: Some(reset as i64 + 5 * 86_400_000),
            status: None,
        },
    ];
    s
}

/// A rig with room for three runs on `o/n`, the Studio's account read through `usage`.
fn paced_rig(s: &Scratch, usage: &Arc<FakeUsage>) -> Rig {
    let mut st = settings(s);
    st.max_per_repo = 3;
    let r = rig_with(s, st);
    r.svc.attach_usage(PaceAccount::Studio, usage.clone());
    r
}

fn pushes_titled(r: &Rig, title: &str) -> Vec<(String, String, String)> {
    lock(&r.rec.pushes)
        .iter()
        .filter(|p| p.0 == title)
        .cloned()
        .collect()
}

const HOUR: u64 = 3_600_000;

#[tokio::test(start_paused = true)]
async fn at_84_percent_a_run_starts_and_at_85_it_waits_never_stopping_a_running_round() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    let reset = now + 2 * HOUR;
    usage.show(84.0, reset, now);
    let a = r.svc.start(free("a")).await.unwrap();
    assert_eq!(a.status, RunStatus::Running, "84% is under the line");

    usage.show(85.0, reset, now);
    let b = r.svc.start(free("b")).await.unwrap();
    assert_eq!(b.status, RunStatus::Queued);
    assert_eq!(b.waiting_for.as_deref(), Some(WAITING_PACING));
    let rec = r.svc.get("s-b").unwrap();
    assert_eq!(rec.resume_at, Some(rfc(reset)), "resume_at is the reset");
    assert_eq!(usage.requests(), 0, "a fresh snapshot needs no request");
    // devjob_list's and the Runs JSON's view of it.
    let listed = r.svc.list_json();
    let row = listed["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["run_id"] == "s-b")
        .unwrap()
        .clone();
    assert_eq!(row["waiting_for"], WAITING_PACING);
    assert_eq!(row["resume_at"], rfc(reset));

    // The running round is never stopped, however many passes see the hold.
    for _ in 0..3 {
        r.svc.pass(now_ms()).await;
    }
    assert_eq!(r.svc.get("s-a").unwrap().status, RunStatus::Running);
    assert!(lock(&r.launcher.booted_out).is_empty());
    assert_eq!(r.svc.get("s-b").unwrap().status, RunStatus::Queued);
    // Distinct from the reactive hold: no run is paused for it.
    assert_eq!(r.svc.list_json()["counts"]["paused"], 0);
}

#[tokio::test(start_paused = true)]
async fn the_hold_lifts_at_the_reset_with_one_request_and_one_push_each_way() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    let reset = now + 2 * HOUR;
    usage.show(91.0, reset, now);
    r.svc.start(free("a")).await.unwrap();
    r.svc.start(free("b")).await.unwrap();
    for _ in 0..3 {
        r.svc.pass(now_ms()).await;
    }
    for id in ["s-a", "s-b"] {
        let rec = r.svc.get(id).unwrap();
        assert_eq!(rec.status, RunStatus::Queued, "{id}");
        assert_eq!(rec.waiting_for.as_deref(), Some(WAITING_PACING), "{id}");
    }
    let paced = pushes_titled(&r, PACED_TITLE);
    assert_eq!(paced.len(), 1, "one push for the hold: {paced:?}");
    assert_eq!(
        paced[0].1,
        format!(
            "The Studio's Claude account at 91% of its 5 hour window, starting again at {}",
            local_clock(reset, now)
        )
    );
    assert!(lock(&r.launcher.bootstrapped).is_empty());

    // Before the reset: still held, and no request, however stale the reading grows.
    r.svc
        .pace_refresh(PaceAccount::Studio, reset - 60_000)
        .await;
    assert_eq!(usage.requests(), 0, "a hold asks nothing until its reset");
    // At the reset the gate asks once, and the window is new.
    usage.answer(Some(3.0), reset + 5 * HOUR);
    let fx = r.svc.pace_refresh(PaceAccount::Studio, reset + 1000).await;
    assert_eq!(usage.requests(), 1, "one request at the reset");
    assert_eq!(
        fx,
        vec![Effect::Push {
            title: RESUMED_TITLE.into(),
            body: "2 held runs are back in the queue".into(),
            run_id: "s-a".into(),
        }]
    );
    for id in ["s-a", "s-b"] {
        let rec = r.svc.get(id).unwrap();
        assert_eq!(rec.resume_at, None, "{id}");
        assert_ne!(rec.waiting_for.as_deref(), Some(WAITING_PACING), "{id}");
    }
    // The queue starts them under its usual rules.
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-a").unwrap().status, RunStatus::Running);
    assert_eq!(r.svc.get("s-b").unwrap().status, RunStatus::Running);
    assert_eq!(pushes_titled(&r, PACED_TITLE).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_stale_snapshot_triggers_exactly_one_request_and_none_while_nothing_waits() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let mut st = settings(&s);
    st.max_concurrent = 1;
    let r = rig_with(&s, st);
    r.svc.attach_usage(PaceAccount::Studio, usage.clone());
    let now = now_ms();
    // Eleven minutes old, and nothing queued: no request.
    usage.show(50.0, now + HOUR, now - 11 * 60_000);
    r.svc.pass(now).await;
    assert_eq!(usage.requests(), 0, "nothing waits, nothing is asked");
    // A start decides on it: one request first.
    usage.answer(Some(50.0), now + HOUR);
    assert_eq!(
        r.svc.start(free("a")).await.unwrap().status,
        RunStatus::Running
    );
    assert_eq!(usage.requests(), 1);
    // A second run waits for the slot; every pass decides again on the fresh snapshot.
    r.svc.start(free("b")).await.unwrap();
    for i in 0..5 {
        r.svc.pass(now + i * 60_000).await;
    }
    assert_eq!(
        usage.requests(),
        1,
        "fresh for ten minutes: no further request"
    );
    // Past ten minutes it is stale again: one more.
    r.svc.pass(now + 11 * 60_000).await;
    assert_eq!(usage.requests(), 2);
}

#[tokio::test(start_paused = true)]
async fn unreadable_usage_holds_nothing_and_asks_at_most_once_in_five_minutes() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    // The last known reading says 99%, but it is stale, and the request fails.
    usage.show(99.0, now + HOUR, now - 30 * 60_000);
    usage.answer(None, 0);
    let a = r.svc.start(free("a")).await.unwrap();
    assert_eq!(a.status, RunStatus::Running, "blind: start as before");
    assert_eq!(usage.requests(), 1);
    assert!(pushes_titled(&r, PACED_TITLE).is_empty());
    let b = r.svc.start(free("b")).await.unwrap();
    assert_eq!(b.status, RunStatus::Running);
    assert_eq!(
        usage.requests(),
        1,
        "within five minutes: no second request"
    );
    r.svc.start(free("c")).await.unwrap();
    r.svc.pass(now + 4 * 60_000).await;
    assert_eq!(usage.requests(), 1);
    // A queued run (no slot is free) and five minutes gone: one more request.
    r.svc.start(free("d")).await.unwrap();
    assert_eq!(r.svc.get("s-d").unwrap().status, RunStatus::Queued);
    r.svc.pass(now + 6 * 60_000).await;
    assert_eq!(usage.requests(), 2);
    // An account with no reader at all is not paced either.
    let s2 = Scratch::new();
    vault_fixture(&s2);
    remote_fixture(&s2);
    let unread = rig(&s2);
    let x = unread.svc.start(free("x")).await.unwrap();
    assert_eq!(x.status, RunStatus::Running);
}

#[tokio::test(start_paused = true)]
async fn a_reply_or_a_start_with_again_overrides_the_hold() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    usage.show(97.0, now + HOUR, now);
    r.svc.start(free("a")).await.unwrap();
    r.svc.start(free("b")).await.unwrap();
    assert_eq!(
        r.svc.get("s-a").unwrap().waiting_for.as_deref(),
        Some(WAITING_PACING)
    );
    // A reply starts the held run at once, with the round it had: no round is added.
    let replied = r.svc.reply_and_pump("s-a", "Go now.").await.unwrap();
    assert_eq!(replied.rounds.len(), 1);
    let a = r.svc.get("s-a").unwrap();
    assert_eq!(a.status, RunStatus::Running);
    assert!(!a.pace_override, "the override is spent once it starts");
    assert_eq!(a.resume_at, None);
    // The other held run still waits.
    assert_eq!(
        r.svc.get("s-b").unwrap().waiting_for.as_deref(),
        Some(WAITING_PACING)
    );
    // A start with `again` is Jeremy asking for it now.
    let c = r
        .svc
        .start(StartRequest {
            again: true,
            ..free("c")
        })
        .await
        .unwrap();
    assert_eq!(c.status, RunStatus::Running);
    assert_eq!(r.svc.get("s-b").unwrap().status, RunStatus::Queued);
}

#[tokio::test(start_paused = true)]
async fn the_studio_and_the_cloud_are_paced_apart() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let studio = FakeUsage::new();
    let cloud = FakeUsage::new();
    let r = paced_rig(&s, &studio);
    r.svc.attach_usage(PaceAccount::Cloud, cloud.clone());
    let now = now_ms();
    let reset = now + HOUR;
    // The Studio's account is nearly used; the cloud's is not.
    studio.show(90.0, reset, now);
    cloud.show(10.0, reset, now);
    let on_cloud = r
        .svc
        .create_on(&free_in("o/n", "up"), Some(CloudPart::default()))
        .unwrap()
        .run_id;
    r.svc.start(free("here")).await.unwrap();
    assert_eq!(
        r.svc.get("s-here").unwrap().waiting_for.as_deref(),
        Some(WAITING_PACING)
    );
    r.svc.pace_cloud(now).await;
    let taken = r.svc.take_for_cloud_at(&s.notes(), now).unwrap();
    assert_eq!(
        taken.run_id, on_cloud,
        "the cloud is not held by the Studio"
    );

    // The other way round: the cloud's account held, the Studio's free.
    let on_cloud2 = r
        .svc
        .create_on(&free_in("o/n", "up2"), Some(CloudPart::default()))
        .unwrap()
        .run_id;
    cloud.show(96.0, reset + HOUR, now);
    r.svc.pace_cloud(now).await;
    assert!(r.svc.take_for_cloud_at(&s.notes(), now).is_none());
    let held = r.svc.get(&on_cloud2).unwrap();
    assert_eq!(held.waiting_for.as_deref(), Some(WAITING_PACING));
    assert_eq!(held.resume_at, Some(rfc(reset + HOUR)));
    assert!(
        held.cloud_limit().is_none(),
        "not the cloud's reactive hold"
    );
    // The Studio's reset comes first: its run starts, the cloud's stays held.
    studio.answer(Some(10.0), reset + 5 * HOUR);
    r.svc.pace_refresh(PaceAccount::Studio, reset + 1000).await;
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-here").unwrap().status, RunStatus::Running);
    // The Studio's lift never lets the cloud's held run go.
    assert_eq!(
        r.svc.get(&on_cloud2).unwrap().waiting_for.as_deref(),
        Some(WAITING_PACING)
    );
    // The cloud's reset: it waits for a cloud slot again, and is taken.
    cloud.answer(Some(1.0), reset + 6 * HOUR);
    r.svc.pace_cloud(reset + HOUR + 1000).await;
    assert_eq!(
        r.svc.get(&on_cloud2).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD)
    );
    assert_eq!(
        r.svc
            .take_for_cloud_at(&s.notes(), reset + HOUR + 1000)
            .map(|x| x.run_id),
        Some(on_cloud2)
    );
}

#[tokio::test(start_paused = true)]
async fn the_reactive_hold_and_pacing_never_lift_each_other() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    usage.show(10.0, now + HOUR, now);
    r.svc.start(free("one")).await.unwrap();
    r.svc.start(free("two")).await.unwrap();
    finish_round(&r, "s-one", 1, None, LIMIT_NO_RESET_FIXTURE);
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-one").unwrap().status, RunStatus::Paused);
    let paused_until = r.svc.get("s-one").unwrap().resume_at;
    // Pacing holds and lifts: the paused run stays paused, its resume_at untouched.
    usage.show(95.0, now + HOUR, now_ms());
    r.svc.start(free("three")).await.unwrap();
    assert_eq!(
        r.svc.get("s-three").unwrap().waiting_for.as_deref(),
        Some("limit"),
        "the reactive hold speaks first"
    );
    usage.answer(Some(5.0), now + 6 * HOUR);
    r.svc
        .pace_refresh(PaceAccount::Studio, now + HOUR + 1000)
        .await;
    let one = r.svc.get("s-one").unwrap();
    assert_eq!(one.status, RunStatus::Paused);
    assert_eq!(one.resume_at, paused_until);
}

#[tokio::test(start_paused = true)]
async fn a_reactive_lift_pushes_runs_resumed_once() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    let r = rig_with(&s, st);
    r.svc.start(free("one")).await.unwrap();
    r.svc.start(free("two")).await.unwrap();
    r.svc.start(free("three")).await.unwrap();
    finish_round(&r, "s-one", 1, None, LIMIT_NO_RESET_FIXTURE);
    finish_round(&r, "s-two", 1, None, LIMIT_NO_RESET_FIXTURE);
    r.svc.pass(now_ms()).await;
    assert!(pushes_titled(&r, RESUMED_TITLE).is_empty());
    // s-three gets past the limit: both paused runs resume, one push says so.
    finish_round(&r, "s-three", 0, Some("ok\n"), STREAM_TEXT);
    r.svc.pass(now_ms()).await;
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-one").unwrap().status, RunStatus::Running);
    assert_eq!(r.svc.get("s-two").unwrap().status, RunStatus::Running);
    let resumed = pushes_titled(&r, RESUMED_TITLE);
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(resumed[0].1, "2 held runs are back in the queue");
}

/// A reviewer that is Claude on the Studio's login (`opus`), beside the scripted Codex one.
struct ClaudeReviewer(Arc<FakeReviewer>);

impl Reviewer for ClaudeReviewer {
    fn check(&self, id: &str) -> Result<ReviewerInfo, String> {
        if id == "opus" {
            return Ok(ReviewerInfo {
                id: id.into(),
                label: "Opus".into(),
                harness: crate::harness::CLAUDE_CODE_ID.into(),
            });
        }
        self.0.check(id)
    }
    fn review(
        &self,
        call: ReviewCall,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        self.0.review(call)
    }
}

#[tokio::test]
async fn a_claude_review_waits_for_the_hold_and_another_models_review_does_not() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let fake = FakeReviewer::answering(vec![Ok(answer("")), Ok(answer(""))]);
    let r = paced_rig(&s, &usage);
    r.svc
        .attach_reviewer(Arc::new(ClaudeReviewer(fake.clone())));
    let now = now_ms();
    let reset = now + 2 * HOUR;
    usage.show(10.0, reset, now);
    r.svc.start(reviewed(free("c"), "opus")).await.unwrap();
    r.svc
        .start(reviewed(free("x"), "codex-write"))
        .await
        .unwrap();
    commit(&r, "s-c", "a.txt", "a\n", "A");
    commit(&r, "s-x", "b.txt", "b\n", "B");
    // The account fills while both rounds run; neither is stopped.
    usage.show(92.0, reset, now_ms());
    finish_round(&r, "s-c", 0, Some("Done.\n"), "");
    finish_round(&r, "s-x", 0, Some("Done.\n"), "");
    settle(&r).await;
    let calls: Vec<String> = lock(&fake.calls)
        .iter()
        .map(|c| c.reviewer.clone())
        .collect();
    assert_eq!(calls, vec!["codex-write".to_string()], "Codex is not paced");
    assert_eq!(r.svc.get("s-c").unwrap().status, RunStatus::Reviewing);
    // At the reset the Claude review runs.
    usage.answer(Some(2.0), reset + 5 * HOUR);
    r.svc.pace_refresh(PaceAccount::Studio, reset + 1000).await;
    settle(&r).await;
    let calls = lock(&fake.calls).len();
    assert_eq!(calls, 2);
}

#[test]
fn the_verdict_holds_at_the_line_on_either_window_until_its_reset() {
    let s = PaceSettings::default();
    let now = 1_796_000_000_000;
    let reset = now + HOUR;
    assert_eq!(pace_verdict(&snapshot(84.9, reset, now), &s, now), None);
    assert_eq!(
        pace_verdict(&snapshot(85.0, reset, now), &s, now),
        Some(PaceHold {
            window: FIVE_HOUR.into(),
            used_percent: 85.0,
            until_ms: reset,
        })
    );
    // A window already reset holds nothing, whatever its last reading said.
    assert_eq!(pace_verdict(&snapshot(99.0, reset, now), &s, reset), None);
    // The seven day window at 95: held until its own, later, reset.
    let mut week = snapshot(10.0, reset, now);
    week.windows[1].used_percent = 95.0;
    let until = reset + 5 * 86_400_000;
    assert_eq!(
        pace_verdict(&week, &s, now).map(|h| (h.window, h.until_ms)),
        Some((SEVEN_DAY.to_string(), until))
    );
    week.windows[1].used_percent = 94.0;
    assert_eq!(pace_verdict(&week, &s, now), None);
    // The keys are checked at boot.
    assert!(s.problems().is_empty());
    let bad = PaceSettings {
        five_hour_pct: 0.0,
        seven_day_pct: 120.0,
    };
    assert_eq!(bad.problems().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn newer_passive_data_ends_a_hold_early_with_no_request() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    usage.show(96.0, now + 4 * HOUR, now);
    r.svc.start(free("a")).await.unwrap();
    assert_eq!(
        r.svc.get("s-a").unwrap().waiting_for.as_deref(),
        Some(WAITING_PACING)
    );
    // The same reading again holds on.
    r.svc.pace_refresh(PaceAccount::Studio, now + 60_000).await;
    assert!(r
        .svc
        .pace_hold_now(PaceAccount::Studio, now + 60_000)
        .is_some());
    // A turn reports the account was reset early: the hold ends, and nothing was asked.
    usage.show(2.0, now + 9 * HOUR, now + 120_000);
    let fx = r.svc.pace_refresh(PaceAccount::Studio, now + 180_000).await;
    assert_eq!(usage.requests(), 0);
    assert_eq!(fx.len(), 1, "{fx:?}");
    assert!(r
        .svc
        .pace_hold_now(PaceAccount::Studio, now + 180_000)
        .is_none());
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-a").unwrap().status, RunStatus::Running);
}

#[tokio::test]
async fn a_start_while_a_usage_request_is_out_waits_for_its_answer() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    // Stale: the first start asks, and its answer is slow to come.
    usage.show(20.0, now + HOUR, now - 30 * 60_000);
    usage.answer(Some(95.0), now + HOUR);
    let gate = Arc::new(tokio::sync::Notify::new());
    *lock(&usage.gate) = Some(gate.clone());
    let first = tokio::spawn({
        let svc = r.svc.clone();
        async move { svc.start(free("a")).await.unwrap() }
    });
    while usage.requests() == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // A second start meanwhile: it must not decide blind and launch.
    let second = tokio::spawn({
        let svc = r.svc.clone();
        async move { svc.start(free("b")).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    gate.notify_one();
    let (a, b) = (first.await.unwrap(), second.await.unwrap());
    assert_eq!(usage.requests(), 1, "one request, its answer shared");
    for run in [a, b] {
        assert_eq!(run.status, RunStatus::Queued, "{}", run.run_id);
        assert_eq!(run.waiting_for.as_deref(), Some(WAITING_PACING));
    }
    assert!(lock(&r.launcher.bootstrapped).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_reading_that_holds_only_a_failure_is_no_reading() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let r = paced_rig(&s, &usage);
    let now = now_ms();
    // What the store keeps after a failed first request: a recent snapshot with no window.
    let mut failed = QuotaSnapshot::new(
        QuotaScopeId::ClaudeSubscription,
        now as i64,
        QuotaSource::Fetched,
    );
    failed.error = Some("usage check rate limited, trying again later".into());
    *lock(&usage.latest) = Some(failed);
    usage.answer(None, 0);
    let a = r.svc.start(free("a")).await.unwrap();
    assert_eq!(a.status, RunStatus::Running, "blind: start as before");
    assert_eq!(
        usage.requests(),
        1,
        "it asks rather than trust an empty reading"
    );
}

#[tokio::test]
async fn an_asked_for_claude_review_decides_on_the_latest_usage_first() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let usage = FakeUsage::new();
    let fake = FakeReviewer::answering(vec![Ok(answer(""))]);
    let r = paced_rig(&s, &usage);
    r.svc
        .attach_reviewer(Arc::new(ClaudeReviewer(fake.clone())));
    let now = now_ms();
    usage.show(10.0, now + HOUR, now);
    r.svc.start(free("c")).await.unwrap();
    commit(&r, "s-c", "a.txt", "a\n", "A");
    finish_round(&r, "s-c", 0, Some("Done.\n"), "");
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-c").unwrap().status, RunStatus::Reported);
    // The account filled since; no hold was decided yet, as nothing waited.
    usage.show(95.0, now + HOUR, now_ms());
    r.svc
        .request_review_and_start("s-c", "opus", None, true)
        .await
        .unwrap();
    r.svc.reviews_settled().await;
    assert!(lock(&fake.calls).is_empty(), "the Claude review waits");
    assert_eq!(r.svc.get("s-c").unwrap().status, RunStatus::Reviewing);
}

#[test]
fn only_an_unanswered_reviewer_is_a_review_still_to_start() {
    let rec = RunRecord {
        status: RunStatus::Reviewing,
        reviews: vec![
            Review {
                n: 1,
                reviewer: "opus".into(),
                status: ReviewStatus::Ready,
                ..Review::default()
            },
            Review {
                n: 2,
                reviewer: "codex-write".into(),
                status: ReviewStatus::Running,
                ..Review::default()
            },
        ],
        ..RunRecord::default()
    };
    assert_eq!(
        HostRuns::open_reviewers(&rec),
        vec!["codex-write".to_string()]
    );
}

/// Counts provider requests, each answering a low five hour window.
#[derive(Default)]
struct CountingFetcher(std::sync::atomic::AtomicUsize);

impl crate::quota::QuotaFetcher for CountingFetcher {
    fn fetch<'a>(
        &'a self,
        scope: QuotaScopeId,
        _cfg: &'a crate::Config,
    ) -> Pin<Box<dyn Future<Output = Result<QuotaSnapshot, crate::quota::QuotaError>> + Send + 'a>>
    {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move { Ok(QuotaSnapshot::new(scope, 0, QuotaSource::Fetched)) })
    }
}

#[tokio::test]
async fn the_studio_reader_asks_the_provider_whatever_the_stores_own_ttl() {
    let now = 1_796_000_000_000u64;
    for (ttl, age) in [(None, 60_000u64), (Some(3600u64), 11 * 60_000)] {
        let fetcher = Arc::new(CountingFetcher::default());
        let store = Arc::new(crate::quota::QuotaStore::with_fetcher(fetcher.clone()));
        let mut cfg = crate::testutil::test_config();
        cfg.quota.ttl_override_secs = ttl;
        store.replace(snapshot(90.0, now - 1000, now - age));
        let reader = StudioUsage {
            quota: store,
            cfg: Arc::new(cfg),
        };
        assert!(reader.refresh(now).await.is_ok(), "ttl {ttl:?}");
        assert_eq!(
            fetcher.0.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one request at the reset or for a stale reading, ttl {ttl:?}"
        );
    }
}
