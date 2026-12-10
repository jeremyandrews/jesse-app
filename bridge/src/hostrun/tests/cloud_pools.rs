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
