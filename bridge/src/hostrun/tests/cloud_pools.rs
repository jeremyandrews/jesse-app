//! Cloud pools (DJ55): each pool has its own Claude account, so its own usage limit hold and
//! its own credential retry. A run's state lives in its `-wip` branch, not in a pool: a held,
//! retried or answered run may go to any pool that may take it, and its record says which pool
//! each round ran on. The Job side is faked, as in `cloud_limit`: what the cloud's watcher
//! hands the record is called directly, at explicit instants.

use super::cloud_authors::{cloud_rig, queued as queued_as};
use super::*;
use crate::hostrun::author::Author;

/// A fixed "now": 2026-11-30 12:00 UTC.
const NOW: u64 = 1_796_040_000_000;
const MINUTE: u64 = 60 * 1000;
const HOUR: u64 = 60 * MINUTE;

fn pools(names: &[(&str, &str, &str)]) -> Vec<CloudPoolInfo> {
    names
        .iter()
        .map(|(n, ns, s)| CloudPoolInfo {
            name: n.to_string(),
            namespace: ns.to_string(),
            secret: s.to_string(),
            land_rounds_only: false,
        })
        .collect()
}

fn two_pools() -> Vec<CloudPoolInfo> {
    pools(&[
        ("main", "jesse-dev", "jesse-dev-agent-keys"),
        ("b", "jesse-dev-b", "keys-b"),
    ])
}

fn rig_wide(s: &Scratch) -> Rig {
    let mut st = settings(s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    let r = rig_with(s, st);
    r.svc.set_cloud_pools(two_pools());
    r
}

fn queued_cloud(r: &Rig, slug: &str, at: u64, part: CloudPart) -> String {
    let id = r
        .svc
        .create_on(&free_in("o/n", slug), Some(part))
        .unwrap()
        .run_id;
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.queued_at = Some(rfc(1_794_000_000_000 + at * 1000));
    })
    .unwrap();
    id
}

/// Take the next run for pool `pool` at `now` and name its Job `job`.
fn take(r: &Rig, s: &Scratch, pool: &str, now: u64, job: &str) -> Option<RunRecord> {
    let rec = r.svc.take_for_cloud_in(&s.notes(), now, pool)?;
    r.svc
        .note_job(&rec.run_id, job, &format!("jesse/{}", rec.run_id))
        .unwrap();
    r.svc.get(&rec.run_id)
}

#[tokio::test(start_paused = true)]
async fn a_run_taken_by_a_pool_says_so_and_records_without_a_pool_read_as_main() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    let rec = take(&r, &s, "b", NOW, "job-a").unwrap();
    assert_eq!(rec.run_id, a);
    assert_eq!(rec.cloud_pool(), Some("b"));
    assert_eq!(rec.round().unwrap().pool.as_deref(), Some("b"));
    // A record written before pools: on the cloud, no pool named. It ran on main.
    update_run(&r.svc.settings.run_dir(&a), |x| {
        x.cloud.as_mut().unwrap().pool = None;
        x.round_mut().unwrap().pool = None;
    })
    .unwrap();
    let old = r.svc.get(&a).unwrap();
    assert_eq!(old.cloud_pool(), Some("main"));
    let json = serde_json::to_value(&old).unwrap();
    assert!(json["cloud"].get("pool").is_none(), "{json}");
    // A run that never went to the cloud has no pool.
    let q = queued_cloud(&r, "q", 2, CloudPart::default());
    assert_eq!(r.svc.get(&q).unwrap().cloud_pool(), None);
}

#[tokio::test(start_paused = true)]
async fn a_limit_on_main_holds_only_main_its_runs_go_to_b_and_main_resumes_at_its_reset() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    take(&r, &s, "main", NOW, "job-a").unwrap();
    let reset = NOW + 3 * HOUR;
    let held = r
        .svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .expect("held");
    assert!(held.first);
    assert!(r.svc.cloud_pool_held("main", NOW));
    assert!(!r.svc.cloud_pool_held("b", NOW));
    // A new run: main takes nothing while held; b takes the oldest queued run, the held one
    // first, since its state is its branch's, not main's.
    let c = queued_cloud(&r, "c", 2, CloudPart::default());
    assert!(r.svc.take_for_cloud_in(&s.notes(), NOW, "main").is_none());
    let on_b = take(&r, &s, "b", NOW + MINUTE, "job-a2").unwrap();
    assert_eq!(on_b.run_id, a);
    assert_eq!(on_b.cloud_pool(), Some("b"));
    assert_eq!(on_b.cloud_limit(), None, "b's account is not held");
    assert_eq!(on_b.resume_at, None);
    assert_eq!(on_b.rounds.len(), 1);
    assert_eq!(on_b.round().unwrap().pool.as_deref(), Some("b"));
    assert_eq!(on_b.round().unwrap().outcome, None);
    // Main is still held, with no run of its own left: nothing for it until its reset.
    assert!(r.svc.cloud_pool_held("main", NOW + HOUR));
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), NOW + HOUR, "main")
        .is_none());
    // b takes the new run too.
    let c_on_b = take(&r, &s, "b", NOW + HOUR, "job-c").unwrap();
    assert_eq!(c_on_b.run_id, c);
    // At main's own reset it takes runs again.
    let d = queued_cloud(&r, "d", 3, CloudPart::default());
    assert!(!r.svc.cloud_pool_held("main", reset + MINUTE));
    let d_on_main = take(&r, &s, "main", reset + MINUTE, "job-d").unwrap();
    assert_eq!(d_on_main.run_id, d);
    assert_eq!(d_on_main.cloud_pool(), Some("main"));
}

#[tokio::test(start_paused = true)]
async fn a_hold_on_b_names_b_and_never_holds_main() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    take(&r, &s, "b", NOW, "job-a").unwrap();
    let reset = NOW + 2 * HOUR;
    r.svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .expect("held");
    let rec = r.svc.get(&a).unwrap();
    assert_eq!(rec.cloud_limit().and_then(|l| l.pool.as_deref()), Some("b"));
    assert!(r.svc.cloud_pool_held("b", NOW));
    assert!(!r.svc.cloud_pool_held("main", NOW));
    // The push says which pool paused.
    let p = lock(&r.rec.pushes).clone();
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].0, "Cloud pool b paused");
    // Main takes it straight away.
    let back = take(&r, &s, "main", NOW + MINUTE, "job-a2").unwrap();
    assert_eq!(back.run_id, a);
    assert_eq!(back.cloud_pool(), Some("main"));
    // A run held while only main exists keeps today's push and record.
    let s2 = Scratch::new();
    vault_fixture(&s2);
    let mut st = settings(&s2);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    let one = rig_with(&s2, st);
    let x = queued_cloud(&one, "x", 1, CloudPart::default());
    take(&one, &s2, "main", NOW, "job-x").unwrap();
    one.svc
        .cloud_held_and_push("job-x", Some(reset), NOW)
        .await
        .unwrap()
        .unwrap();
    let rec = one.svc.get(&x).unwrap();
    assert_eq!(rec.cloud_limit().unwrap().pool, None);
    assert_eq!(lock(&one.rec.pushes)[0].0, CLOUD_PAUSED_TITLE);
}

#[tokio::test(start_paused = true)]
async fn a_run_pinned_to_a_pool_goes_only_there() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let pinned = queued_cloud(
        &r,
        "p",
        1,
        CloudPart {
            pinned_pool: Some("main".into()),
            ..CloudPart::default()
        },
    );
    let free = queued_cloud(&r, "f", 2, CloudPart::default());
    // b passes the pinned run over for the next.
    assert_eq!(take(&r, &s, "b", NOW, "job-f").unwrap().run_id, free);
    assert_eq!(take(&r, &s, "main", NOW, "job-p").unwrap().run_id, pinned);
}

#[tokio::test(start_paused = true)]
async fn each_round_records_its_pool_and_a_further_round_may_go_to_another() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_wide(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    take(&r, &s, "main", NOW, "job-a").unwrap();
    // Its Job pushed its branch.
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(s.base.join("remote/o/n.git"))
        .args(["branch", &format!("jesse/{a}"), "main"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    // Round 1 ends asking a question; the answer queues round 2 on the same branch.
    let end = CloudEnd {
        job: "job-a".into(),
        status: RunStatus::NeedsYou,
        report_path: Some("Inbox/a.md".into()),
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: true,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    };
    r.svc.cloud_ended(&end).unwrap();
    r.svc.reply_to(&a, "and the tests").unwrap();
    let round2 = take(&r, &s, "b", NOW + HOUR, "job-a-2").unwrap();
    assert_eq!(round2.rounds.len(), 2);
    assert_eq!(round2.rounds[0].pool.as_deref(), Some("main"));
    assert_eq!(round2.rounds[1].pool.as_deref(), Some("b"));
    assert_eq!(round2.cloud_pool(), Some("b"));
}

#[tokio::test(start_paused = true)]
async fn a_credential_failure_on_b_passes_the_agent_over_on_b_alone_and_names_b_s_secret() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    r.svc.set_cloud_pools(two_pools());
    let id = queued_as(&r, "k", Some("codex"), 1);
    let rec = take(&r, &s, "b", NOW, "job-k").unwrap();
    assert_eq!(rec.run_id, id);
    r.svc
        .cloud_credential_failed_and_push("job-k", Author::Codex, NOW)
        .await
        .unwrap()
        .expect("owned");
    assert!(!r.svc.cloud_agent_available_in(Author::Codex, NOW, "b"));
    assert!(r.svc.cloud_agent_available_in(Author::Codex, NOW, "main"));
    // The pre-pool reading is main's.
    assert!(r.svc.cloud_agent_available(Author::Codex, NOW));
    let rec = r.svc.get(&id).unwrap();
    let f = &rec.cloud.as_ref().unwrap().credential_failures[0];
    assert_eq!(f.pool.as_deref(), Some("b"));
    let p = lock(&r.rec.pushes).clone();
    let body = &p
        .iter()
        .find(|x| x.0 == "Cloud Codex credential failed")
        .expect("pushed")
        .1;
    assert!(body.contains("pool b"), "{body}");
    assert!(body.contains("namespace jesse-dev-b"), "{body}");
    assert!(body.contains("Secret keys-b"), "{body}");
    assert!(!body.contains("jesse-dev-agent-keys"), "{body}");
}

#[test]
fn with_one_pool_the_credential_message_is_todays() {
    // Today's words, written out as the bridge before pools wrote them.
    let today = format!(
        "Codex's cloud credential ({} in Secret jesse-dev-agent-keys) is missing or was refused \
         on job-k; no cloud run overflows to Codex until {}",
        author::cloud_credential_keys(Author::Codex),
        local_clock(NOW + HOUR, NOW)
    );
    let main = pools(&[("main", "jesse-dev", "jesse-dev-agent-keys")]);
    assert_eq!(
        cloud_credential_body_in(Author::Codex, "job-k", NOW + HOUR, NOW, &main, "main"),
        today
    );
    assert_eq!(
        cloud_credential_body(Author::Codex, "job-k", NOW + HOUR, NOW),
        today
    );
}

#[tokio::test(start_paused = true)]
async fn a_pool_held_when_another_pool_took_its_run_stays_held_across_a_restart() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    take(&r, &s, "main", NOW, "job-a").unwrap();
    let reset = NOW + 3 * HOUR;
    r.svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .expect("held");
    // b takes main's only held run: nothing main holds is left on a run of its own.
    assert_eq!(take(&r, &s, "b", NOW + MINUTE, "job-a2").unwrap().run_id, a);
    // The bridge restarts: a new queue over the same runs.
    drop(r);
    let r = rig_wide(&s);
    assert!(r.svc.cloud_pool_held("main", NOW + HOUR));
    assert_eq!(
        r.svc.cloud_pool_resume_at("main", NOW + HOUR),
        Some(rfc(reset))
    );
    queued_cloud(&r, "c", 2, CloudPart::default());
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), NOW + HOUR, "main")
        .is_none());
    // At its reset it takes runs again.
    assert!(!r.svc.cloud_pool_held("main", reset + MINUTE));
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), reset + MINUTE, "main")
        .is_some());
}

#[tokio::test(start_paused = true)]
async fn a_run_pinned_to_a_held_pool_waits_for_that_pool_s_limit_and_is_counted_on_its_line() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    // b's account is held, main's is not.
    queued_cloud(&r, "a", 1, CloudPart::default());
    take(&r, &s, "b", NOW, "job-a").unwrap();
    r.svc
        .cloud_held_and_push("job-a", Some(NOW + 2 * HOUR), NOW)
        .await
        .unwrap()
        .expect("held");
    let pinned = queued_cloud(
        &r,
        "p",
        2,
        CloudPart {
            pinned_pool: Some("b".into()),
            ..CloudPart::default()
        },
    );
    let free = queued_cloud(&r, "f", 3, CloudPart::default());
    assert!(!r.svc.cloud_hold_pass(), "not every pool is held");
    assert_eq!(
        r.svc.get(&pinned).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD_LIMIT)
    );
    assert_ne!(
        r.svc.get(&free).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD_LIMIT)
    );
    let states = r.svc.cloud_pool_states(NOW);
    assert!(states["b"].held);
    assert_eq!(states["b"].pinned_waiting, 1);
    assert!(!states["main"].held);
    assert_eq!(states["main"].pinned_waiting, 0);
}

// ---- A POOL RESERVED FOR LAND ROUNDS (DJ74) ----------------------------------------------------

/// Pool `main` and pool `r`, which sets `land_rounds_only`.
fn reserved_pools() -> Vec<CloudPoolInfo> {
    let mut p = pools(&[
        ("main", "jesse-dev", "jesse-dev-agent-keys"),
        ("r", "jesse-dev-r", "keys-r"),
    ]);
    p[1].land_rounds_only = true;
    p
}

fn rig_reserved(s: &Scratch) -> Rig {
    let r = rig_wide(s);
    r.svc.set_cloud_pools(reserved_pools());
    r
}

const PR: &str = "https://github.com/o/n/pull/7";

/// A cloud run `slug` whose first round ran on main and ended `status` naming `pull`, then
/// answered: its second round queued.
fn answered(r: &Rig, s: &Scratch, slug: &str, at: u64, pull: Option<&str>) -> String {
    let id = queued_cloud(r, slug, at, CloudPart::default());
    let job = format!("job-{slug}");
    let rec = r.svc.take_for_cloud_in(&s.notes(), NOW, "main").unwrap();
    assert_eq!(rec.run_id, id);
    r.svc.note_job(&id, &job, &format!("jesse/{id}")).unwrap();
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(s.base.join("remote/o/n.git"))
        .args(["branch", &format!("jesse/{id}"), "main"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let end = CloudEnd {
        job,
        status: RunStatus::NeedsYou,
        report_path: Some(format!("Inbox/{slug}.md")),
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: pull.is_none(),
        pull_request: pull.map(str::to_string),
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    };
    r.svc.cloud_ended(&end).unwrap();
    r.svc.reply_to(&id, "and the tests").unwrap();
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::Queued, "{rec:?}");
    assert_eq!(rec.rounds.len(), 2);
    id
}

#[tokio::test(start_paused = true)]
async fn a_reserved_pool_never_takes_a_new_run_even_when_nothing_else_waits() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_reserved(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    assert!(r.svc.take_for_cloud_in(&s.notes(), NOW, "r").is_none());
    assert_eq!(r.svc.get(&a).unwrap().status, RunStatus::Queued);
    // Main takes it, and records it as a new run's Job.
    let rec = take(&r, &s, "main", NOW, "job-a").unwrap();
    assert_eq!(rec.run_id, a);
    assert_eq!(rec.round().unwrap().kind, Some(CloudJobKind::New));
}

#[tokio::test(start_paused = true)]
async fn a_reply_round_of_a_run_with_an_open_pull_request_may_use_the_reserved_pool() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let a = answered(&r, &s, "a", 1, Some(PR));
    let rec = take(&r, &s, "r", NOW + HOUR, "job-a-2").expect("r takes the round");
    assert_eq!(rec.run_id, a);
    assert_eq!(rec.cloud_pool(), Some("r"));
    assert_eq!(rec.rounds[0].kind, Some(CloudJobKind::New));
    assert_eq!(rec.rounds[1].kind, Some(CloudJobKind::Round));
    assert_eq!(rec.rounds[1].pool.as_deref(), Some("r"));
}

#[tokio::test(start_paused = true)]
async fn a_run_without_an_open_pull_request_may_not_use_the_reserved_pool() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    // A reply to a run that never opened a pull request.
    let a = answered(&r, &s, "a", 1, None);
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), NOW + HOUR, "r")
        .is_none());
    // A run whose pull request merged or closed: it is open no more.
    let b = answered(&r, &s, "b", 2, Some(PR));
    update_run(&r.svc.settings.run_dir(&b), |x| {
        x.landing = Some(Landing {
            url: PR.into(),
            ended: Some("merged".into()),
            ..Landing::default()
        });
    })
    .unwrap();
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), NOW + HOUR, "r")
        .is_none());
    // Main takes both, a as a reply.
    let rec = take(&r, &s, "main", NOW + HOUR, "job-a-2").unwrap();
    assert_eq!(rec.run_id, a);
    assert_eq!(rec.rounds[1].kind, Some(CloudJobKind::Reply));
    assert_eq!(
        take(&r, &s, "main", NOW + HOUR, "job-b-2").unwrap().run_id,
        b
    );
}

#[tokio::test(start_paused = true)]
async fn a_land_round_takes_the_reserved_slot_ahead_of_an_older_higher_priority_new_run() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    // The land sweep's round: automatic, on a run whose pull request it watches.
    let land = answered(&r, &s, "land", 2, Some(PR));
    // A new run queued before it, at a higher priority.
    let old = queued_cloud(&r, "old", 1, CloudPart::default());
    update_run(&r.svc.settings.run_dir(&old), |x| {
        x.priority = Priority::Urgent
    })
    .unwrap();
    update_run(&r.svc.settings.run_dir(&land), |x| {
        x.round_mut().unwrap().auto = Some(AUTO_LAND.into());
        x.landing = Some(Landing {
            url: PR.into(),
            ..Landing::default()
        });
    })
    .unwrap();
    let rec = take(&r, &s, "r", NOW + HOUR, "job-land-2").expect("r takes the land round");
    assert_eq!(rec.run_id, land);
    assert_eq!(rec.round().unwrap().kind, Some(CloudJobKind::Round));
    // r's next slot is no more the older run's than its first was.
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), NOW + HOUR, "r")
        .is_none());
    assert_eq!(r.svc.get(&old).unwrap().status, RunStatus::Queued);
    assert_eq!(
        take(&r, &s, "main", NOW + HOUR, "job-old").unwrap().run_id,
        old
    );
}

/// A round of the trial: `kind` on `pool`, queued, started and finished at minutes after `t0`.
fn trial_round(
    kind: CloudJobKind,
    pool: &str,
    t0: u64,
    (queued, started, finished): (i64, i64, Option<i64>),
) -> RunRecord {
    let at = |m: i64| rfc((t0 as i64 + m * MINUTE as i64) as u64);
    RunRecord {
        rounds: vec![Round {
            n: 1,
            queued_at: at(queued),
            started_at: Some(at(started)),
            finished_at: finished.map(at),
            pool: Some(pool.into()),
            kind: Some(kind),
            ..Round::default()
        }],
        ..RunRecord::default()
    }
}

#[test]
fn the_pool_trial_counts_round_waits_and_idle_minutes_on_a_scripted_clock() {
    let t0 = NOW;
    let now = t0 + 120 * MINUTE;
    let runs = vec![
        // On r: a round queued at 10, started at 12 (2 minutes), done at 40.
        trial_round(CloudJobKind::Round, "r", t0, (10, 12, Some(40))),
        // On r: a round queued at 50, started at 60 (10 minutes), still running.
        trial_round(CloudJobKind::Round, "r", t0, (50, 60, None)),
        // On r: started before the window, done 5 minutes into it.
        trial_round(CloudJobKind::Round, "r", t0, (-40, -30, Some(5))),
        // On main: a new run, and a round that waited 30 seconds.
        trial_round(CloudJobKind::New, "main", t0, (0, 5, Some(30))),
        RunRecord {
            rounds: vec![
                Round {
                    n: 1,
                    ..Round::default()
                },
                Round {
                    n: 2,
                    queued_at: rfc(t0 + 20 * MINUTE),
                    started_at: Some(rfc(t0 + 20 * MINUTE + 30_000)),
                    pool: Some("main".into()),
                    kind: Some(CloudJobKind::Round),
                    ..Round::default()
                },
            ],
            ..RunRecord::default()
        },
        // A Studio round: no pool, never counted.
        RunRecord {
            rounds: vec![Round {
                n: 1,
                queued_at: rfc(t0),
                started_at: Some(rfc(t0 + MINUTE)),
                ..Round::default()
            }],
            ..RunRecord::default()
        },
    ];
    let r = pool_trial(&runs, "r", 1, true, t0, now);
    assert_eq!(
        r,
        PoolTrial {
            jobs_started: 2,
            rounds_started: 2,
            median_round_wait_secs: Some(360),
            longest_round_wait_secs: Some(600),
            // 120 minutes, less 28 + 60 + 5 busy.
            idle_minutes: Some(27),
        }
    );
    let main = pool_trial(&runs, "main", 3, false, t0, now);
    assert_eq!(
        main,
        PoolTrial {
            jobs_started: 2,
            rounds_started: 1,
            median_round_wait_secs: Some(30),
            longest_round_wait_secs: Some(30),
            idle_minutes: None,
        }
    );
    // A later window: only the round started at 60, and r was busy all of it.
    let late = pool_trial(&runs, "r", 1, true, t0 + 60 * MINUTE, now);
    assert_eq!(late.jobs_started, 1);
    assert_eq!(late.median_round_wait_secs, Some(600));
    assert_eq!(late.idle_minutes, Some(0));
    // Two slots: the second sat idle all 120 minutes.
    assert_eq!(
        pool_trial(&runs, "r", 2, true, t0, now).idle_minutes,
        Some(147)
    );
    // An odd count's median is its middle wait; nothing started, no wait.
    let three = vec![
        trial_round(CloudJobKind::Round, "r", t0, (0, 1, Some(2))),
        trial_round(CloudJobKind::Round, "r", t0, (0, 5, Some(6))),
        trial_round(CloudJobKind::Round, "r", t0, (0, 9, Some(10))),
    ];
    let t = pool_trial(&three, "r", 1, true, t0, now);
    assert_eq!(t.median_round_wait_secs, Some(300));
    assert_eq!(t.longest_round_wait_secs, Some(540));
    assert_eq!(t.idle_minutes, Some(117));
    let none = pool_trial(&[], "r", 1, true, t0, now);
    assert_eq!(none.median_round_wait_secs, None);
    assert_eq!(none.idle_minutes, Some(120));
}

#[tokio::test(start_paused = true)]
async fn a_later_job_that_reports_no_pull_request_takes_the_run_off_the_reserved_pool() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let a = answered(&r, &s, "a", 1, Some(PR));
    take(&r, &s, "r", NOW + HOUR, "job-a-2").expect("r takes the round");
    // Round 2's Job ends naming no pull request: the run's newest report has none open.
    let end = CloudEnd {
        job: "job-a-2".into(),
        status: RunStatus::NeedsYou,
        report_path: Some("Inbox/a-2.md".into()),
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: true,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    };
    r.svc.cloud_ended(&end).unwrap();
    assert_eq!(r.svc.get(&a).unwrap().open_pull(), None);
    r.svc.reply_to(&a, "and the docs").unwrap();
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), NOW + 2 * HOUR, "r")
        .is_none());
    assert_eq!(
        take(&r, &s, "main", NOW + 2 * HOUR, "job-a-3")
            .unwrap()
            .run_id,
        a
    );
}

#[tokio::test(start_paused = true)]
async fn a_run_that_reported_its_pull_request_before_the_key_was_on_may_use_the_reserved_pool() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    // No pool reserved while its first Job runs and reports.
    let r = rig_wide(&s);
    r.svc.set_cloud_pools(pools(&[
        ("main", "jesse-dev", "jesse-dev-agent-keys"),
        ("r", "jesse-dev-r", "keys-r"),
    ]));
    let a = answered(&r, &s, "a", 1, Some(PR));
    // The key goes on (a restart with it set), then the answered round is placed.
    r.svc.set_cloud_pools(reserved_pools());
    let rec = take(&r, &s, "r", NOW + HOUR, "job-a-2").expect("r takes the round");
    assert_eq!(rec.run_id, a);
    assert_eq!(rec.round().unwrap().kind, Some(CloudJobKind::Round));
}

#[tokio::test(start_paused = true)]
async fn a_queued_run_pinned_to_a_pool_that_became_reserved_is_unpinned_and_starts_elsewhere() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let pinned = queued_cloud(
        &r,
        "p",
        1,
        CloudPart {
            pinned_pool: Some("r".into()),
            ..CloudPart::default()
        },
    );
    r.svc.set_cloud_pools(reserved_pools());
    assert!(r.svc.take_for_cloud_in(&s.notes(), NOW, "r").is_none());
    let rec = take(&r, &s, "main", NOW, "job-p").expect("main takes it");
    assert_eq!(rec.run_id, pinned);
    assert_eq!(rec.cloud.as_ref().unwrap().pinned_pool, None);
}

#[tokio::test(start_paused = true)]
async fn a_new_run_waits_for_the_limit_when_every_pool_it_may_use_is_held() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_reserved(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    take(&r, &s, "main", NOW, "job-a").unwrap();
    r.svc
        .cloud_held("job-a", Some(NOW + 3 * HOUR), NOW)
        .unwrap()
        .expect("held");
    assert!(r.svc.cloud_pool_held("main", NOW));
    assert!(!r.svc.cloud_pool_held("r", NOW));
    // Main is held and r is reserved: a new run can only wait for main's limit.
    let c = queued_cloud(&r, "c", 2, CloudPart::default());
    assert!(r.svc.take_for_cloud_in(&s.notes(), NOW, "r").is_none());
    assert_eq!(
        r.svc.get(&c).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD_LIMIT)
    );
    assert_eq!(
        r.svc.get(&a).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD_LIMIT)
    );
}

#[tokio::test(start_paused = true)]
async fn a_round_held_on_main_and_retried_on_the_reserved_pool_counts_both_jobs() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let a = answered(&r, &s, "a", 1, Some(PR));
    // Round 2 starts on main at NOW + 1h and main's limit refuses it at + 1h 10m.
    take(&r, &s, "main", NOW + HOUR, "job-a-2").unwrap();
    r.svc
        .cloud_held("job-a-2", Some(NOW + 5 * HOUR), NOW + HOUR + 10 * MINUTE)
        .unwrap()
        .expect("held");
    // r takes it again 5 minutes later.
    let rec = take(&r, &s, "r", NOW + HOUR + 15 * MINUTE, "job-a-2b").unwrap();
    assert_eq!(rec.run_id, a);
    let round = rec.round().unwrap();
    assert_eq!(round.attempts.len(), 1, "{round:?}");
    assert_eq!(round.attempts[0].pool.as_deref(), Some("main"));
    let runs = vec![rec.clone()];
    let now = NOW + 2 * HOUR;
    let main = pool_trial(&runs, "main", 1, false, NOW, now);
    assert_eq!(main.jobs_started, 2, "round 1 and round 2's first Job");
    assert_eq!(main.rounds_started, 1);
    let on_r = pool_trial(&runs, "r", 1, true, NOW, now);
    assert_eq!(on_r.jobs_started, 1);
    assert_eq!(on_r.rounds_started, 1);
    // Its wait on r runs from when main's hold sent it back.
    assert_eq!(on_r.median_round_wait_secs, Some(5 * 60));
    // r was busy from + 1h 15m to + 2h: 75 of 120 minutes idle.
    assert_eq!(on_r.idle_minutes, Some(75));
}

#[tokio::test(start_paused = true)]
async fn a_capped_job_s_continuation_counts_as_a_job_on_its_pool_and_not_a_round() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let a = answered(&r, &s, "a", 1, Some(PR));
    take(&r, &s, "r", NOW + HOUR, "job-a-2").unwrap();
    let end = CloudEnd {
        job: "job-a-2".into(),
        status: RunStatus::Failed,
        report_path: None,
        continued_as: Some("job-a-2-c2".into()),
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    };
    r.svc.cloud_ended(&end).unwrap();
    let rec = r.svc.get(&a).unwrap();
    let cont = rec.round().unwrap();
    assert_eq!(cont.kind, Some(CloudJobKind::Continuation));
    assert_eq!(cont.pool.as_deref(), Some("r"));
    assert_eq!(
        rec.open_pull(),
        Some(PR),
        "a continuation reports nothing yet"
    );
    let t = pool_trial(&[rec], "r", 1, true, NOW, now_ms().max(NOW + 2 * HOUR));
    assert_eq!(t.jobs_started, 2);
    assert_eq!(t.rounds_started, 1);
}

#[tokio::test(start_paused = true)]
async fn a_run_the_cloud_refuses_is_no_job_started() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_reserved(&s);
    let a = queued_cloud(&r, "a", 1, CloudPart::default());
    let rec = r.svc.take_for_cloud_in(&s.notes(), NOW, "main").unwrap();
    assert_eq!(rec.round().unwrap().kind, Some(CloudJobKind::New));
    r.svc.refused_by_cloud(&a, "no such repository").unwrap();
    let rec = r.svc.get(&a).unwrap();
    assert_eq!(rec.status, RunStatus::Failed);
    let t = pool_trial(&[rec], "main", 1, false, NOW - HOUR, NOW + HOUR);
    assert_eq!(t.jobs_started, 0);
}

#[test]
fn each_reserved_pool_s_trial_runs_from_its_own_start() {
    let s = Scratch::new();
    let r = rig_with(&s, settings(&s));
    let t0 = NOW;
    let now = t0 + 48 * HOUR;
    // r1 on since t0, r2 since a day later; main reports from the earliest.
    let lines = r.svc.cloud_pool_trials(
        &[
            ("main".into(), 3, false, t0),
            ("r1".into(), 1, true, t0),
            ("r2".into(), 1, true, t0 + 24 * HOUR),
        ],
        now,
    );
    assert_eq!(lines["r1"]["since"], rfc(t0));
    assert_eq!(lines["r1"]["since_on"]["idle_minutes"], 48 * 60);
    assert_eq!(lines["r2"]["since"], rfc(t0 + 24 * HOUR));
    assert_eq!(lines["r2"]["since_on"]["idle_minutes"], 24 * 60);
    assert_eq!(lines["r2"]["last_24h"]["idle_minutes"], 24 * 60);
    assert_eq!(lines["main"]["since"], rfc(t0));
}

// ---- DJ76: A LAND ROUND ONLY LANDS -------------------------------------------------------------

/// A land round of a run with pull request [`PR`], taken by the reserved pool `r` as its Job
/// `job-<slug>-2`.
fn land_round_on_reserved(r: &Rig, s: &Scratch, slug: &str) -> String {
    let id = answered(r, s, slug, 2, Some(PR));
    update_run(&r.svc.settings.run_dir(&id), |x| {
        let cur = x.round_mut().unwrap();
        cur.auto = Some(AUTO_LAND.into());
        // As the land sweep queues it: with its budget.
        cur.agent_budget_minutes = Some(60);
        x.landing = Some(Landing {
            url: PR.into(),
            ..Landing::default()
        });
        x.priority = Priority::High;
    })
    .unwrap();
    let rec = take(r, s, "r", NOW + HOUR, &format!("job-{slug}-2")).expect("r takes it");
    assert_eq!(rec.run_id, id);
    id
}

fn land_end(job: &str, status: RunStatus, why: &str) -> CloudEnd {
    CloudEnd {
        job: job.into(),
        status,
        report_path: Some(format!("Inbox/{job}.md")),
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: Some(PR.into()),
        wants_normal_round: Some(why.into()),
        handoff_checkpoint: None,
        blocked_main_red: None,
    }
}

/// What both ends below must come to: the next round a normal one at the run's own priority,
/// queued, that the reserved pool refuses and `main` takes.
fn assert_handed_off(r: &Rig, s: &Scratch, id: &str, why: &str) {
    let rec = r.svc.get(id).unwrap();
    assert_eq!(rec.status, RunStatus::Queued, "{rec:?}");
    assert_eq!(rec.rounds.len(), 3);
    assert_eq!(rec.rounds[1].handed_off.as_deref(), Some(why));
    let next = rec.round().unwrap();
    assert_eq!(
        next.auto.as_deref(),
        Some(crate::hostrun::land::AUTO_HANDOFF)
    );
    let text = next.text.as_deref().unwrap();
    assert!(text.contains(why), "{text}");
    assert!(text.contains("This is a normal round"), "{text}");
    assert!(!text.contains("-wip"), "no checkpoint was named: {text}");
    assert_eq!(rec.priority, Priority::High, "the run's own priority");
    assert!(!rec.is_pull_round(), "not a round the reserved pool takes");
    assert!(
        rec.landing.as_ref().is_some_and(|l| !l.due),
        "the land sweep does not round it meanwhile: {:?}",
        rec.landing
    );
    assert_eq!(rec.attention, None, "nothing for Jeremy: it is moving");
    assert_eq!(
        crate::hostrun::land::fresh_handoff(&rec),
        Some(crate::hostrun::land::handoff_line(why))
    );
    // The reserved pool refuses it, with nothing else waiting; main takes it.
    assert!(r
        .svc
        .take_for_cloud_in(&s.notes(), NOW + 2 * HOUR, "r")
        .is_none());
    let taken = take(r, s, "main", NOW + 2 * HOUR, "job-next").expect("main takes it");
    assert_eq!(taken.run_id, id);
    assert_eq!(taken.round().unwrap().pool.as_deref(), Some("main"));
    assert_ne!(taken.round().unwrap().kind, Some(CloudJobKind::Round));
    // Its retry may not use the reserved pool either.
    assert!(!r.svc.get(id).unwrap().is_pull_round());
}

#[tokio::test(start_paused = true)]
async fn a_land_round_over_its_agent_budget_queues_a_normal_round_the_reserved_pool_refuses() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let id = land_round_on_reserved(&r, &s, "big");
    let why = crate::hostrun::land::over_budget_reason(60);
    // The Job's agent stopped at its 60 minute limit and was not continued: `failed`.
    let rec = r
        .svc
        .cloud_ended(&land_end("job-big-2", RunStatus::Failed, &why))
        .unwrap();
    assert_eq!(rec.status, RunStatus::Queued, "{rec:?}");
    assert_handed_off(&r, &s, &id, &why);
}

#[tokio::test(start_paused = true)]
async fn a_land_round_that_says_it_needs_a_normal_round_queues_one_the_reserved_pool_refuses() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let id = land_round_on_reserved(&r, &s, "asks");
    let why = crate::hostrun::land::ASKED_REASON;
    r.svc
        .cloud_ended(&land_end("job-asks-2", RunStatus::Reported, why))
        .unwrap();
    assert_handed_off(&r, &s, &id, why);
}

#[tokio::test(start_paused = true)]
async fn a_round_that_is_not_a_land_round_ignores_wants_normal_round() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    // A reply round of a run with an open pull request, taken by the reserved pool.
    let id = answered(&r, &s, "reply", 2, Some(PR));
    take(&r, &s, "r", NOW + HOUR, "job-reply-2").expect("r takes the reply round");
    let rec = r
        .svc
        .cloud_ended(&land_end(
            "job-reply-2",
            RunStatus::Reported,
            crate::hostrun::land::ASKED_REASON,
        ))
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reported, "{rec:?}");
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.round().unwrap().handed_off, None);
    assert_eq!(r.svc.get(&id).unwrap().rounds.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_normal_round_starts_from_the_checkpoint_the_land_round_s_job_saved() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let id = land_round_on_reserved(&r, &s, "cp");
    let why = crate::hostrun::land::over_budget_reason(60);
    let mut end = land_end("job-cp-2", RunStatus::Failed, &why);
    end.handoff_checkpoint = Some("c0ffee1".into());
    r.svc.cloud_ended(&end).unwrap();
    let rec = r.svc.get(&id).unwrap();
    let text = rec.round().unwrap().text.clone().unwrap();
    let slug = crate::devjob::cloud::record_slug(&rec);
    assert!(
        text.contains(&format!("`jesse/{slug}-wip` at commit c0ffee1")),
        "{text}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_handoff_whose_normal_round_cannot_be_queued_goes_to_jeremy() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let id = land_round_on_reserved(&r, &s, "gone");
    // The run's branch is gone from origin: nothing to continue from.
    let branch = r.svc.get(&id).unwrap().branch;
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(s.base.join("remote/o/n.git"))
        .args(["branch", "-D", &branch])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let why = crate::hostrun::land::ASKED_REASON;
    let rec = r
        .svc
        .cloud_ended(&land_end("job-gone-2", RunStatus::Reported, why))
        .unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou, "{rec:?}");
    assert_eq!(rec.rounds.len(), 2, "nothing queued");
    let a = rec.attention.as_ref().expect("on the attention list");
    assert!(a.reason.contains("could not be queued"), "{a:?}");
}

#[tokio::test(start_paused = true)]
async fn a_land_round_queued_before_the_budget_ignores_wants_normal_round() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reserved(&s);
    let id = land_round_on_reserved(&r, &s, "old");
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.round_mut().unwrap().agent_budget_minutes = None;
    })
    .unwrap();
    let rec = r
        .svc
        .cloud_ended(&land_end(
            "job-old-2",
            RunStatus::Reported,
            crate::hostrun::land::ASKED_REASON,
        ))
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reported, "{rec:?}");
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.round().unwrap().handed_off, None);
}
