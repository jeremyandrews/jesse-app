//! The dev-agent image channel's side of the queue (DJ61): a run whose Job struck a newly
//! promoted image goes back to the queue unreported and not charged a round, and queued cloud
//! runs say when they wait for the first image smoke.

use super::*;

/// A fixed "now": 2026-12-07 12:00 UTC.
const NOW: u64 = 1_796_644_800_000;

fn rig_wide(s: &Scratch) -> Rig {
    let mut st = settings(s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    rig_with(s, st)
}

fn queued_cloud(r: &Rig, slug: &str) -> String {
    let id = r
        .svc
        .create_on(&free_in("o/n", slug), Some(CloudPart::default()))
        .unwrap()
        .run_id;
    update_run(&r.svc.settings.run_dir(&id), |x| x.host = RunHost::Cloud).unwrap();
    id
}

fn running_cloud(r: &Rig, s: &Scratch, slug: &str, job: &str) -> String {
    let id = queued_cloud(r, slug);
    let took = r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap();
    assert_eq!(took.run_id, id);
    r.svc.note_job(&id, job, &format!("jesse/{slug}")).unwrap();
    id
}

#[tokio::test(start_paused = true)]
async fn a_struck_run_goes_back_to_the_queue_unreported_and_is_taken_again_in_the_same_round() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a");
    let before = r.svc.get(&a).unwrap();

    let rec = r
        .svc
        .cloud_image_struck("job-a", "failure_kind: runner", NOW)
        .unwrap()
        .expect("its run went back");
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.waiting_for.as_deref(), Some(WAITING_CLOUD));
    assert_eq!(rec.rounds.len(), 1, "not charged a round");
    assert_eq!(rec.round().unwrap().outcome, Some(RunStatus::Held));
    assert_eq!(rec.round().unwrap().report_path, None, "never reported");
    assert_eq!(rec.branch, before.branch, "it continues from its branch");
    let part = rec.cloud.clone().unwrap();
    assert!(part.jobs.is_empty(), "{part:?}");
    assert_eq!(part.job_name, None);
    assert_eq!(part.image_struck, vec!["job-a".to_string()]);
    assert!(rec.owns_job("job-a"), "the struck Job is still the run's");
    assert!(rec
        .error
        .as_deref()
        .unwrap()
        .contains("failure_kind: runner"));

    // A retried pass changes nothing.
    let again = r
        .svc
        .cloud_image_struck("job-a", "failure_kind: runner", NOW)
        .unwrap()
        .unwrap();
    assert_eq!(again, r.svc.get(&a).unwrap());

    // Taken again: the same round, no longer held.
    let took = r.svc.take_for_cloud_at(&s.notes(), NOW + 1000).unwrap();
    assert_eq!(took.run_id, a);
    assert_eq!(took.rounds.len(), 1);
    assert_eq!(took.round().unwrap().outcome, None);
    assert_eq!(took.status, RunStatus::Running);
}

#[tokio::test(start_paused = true)]
async fn a_job_no_running_run_owns_is_not_queued() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    assert!(r
        .svc
        .cloud_image_struck("job-x", "its pod never started", NOW)
        .unwrap()
        .is_none());
}

#[tokio::test(start_paused = true)]
async fn queued_cloud_runs_say_they_wait_for_the_first_image_smoke_and_stop_once_it_passes() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = queued_cloud(&r, "a");
    assert_eq!(
        r.svc.get(&a).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD)
    );
    r.svc.cloud_image_wait(true);
    assert_eq!(
        r.svc.get(&a).unwrap().waiting_for.as_deref(),
        Some(WAITING_IMAGE_SMOKE)
    );
    r.svc.cloud_image_wait(false);
    assert_eq!(
        r.svc.get(&a).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD)
    );
    // With an image in hand, later passes leave the runs alone: a record set to waiting
    // for the smoke by hand stays so, since nothing scans again until the smoke wait is on.
    crate::hostrun::update_run(&r.svc.settings.run_dir(&a), |x| {
        x.waiting_for = Some(WAITING_IMAGE_SMOKE.into())
    })
    .unwrap();
    r.svc.cloud_image_wait(false);
    assert_eq!(
        r.svc.get(&a).unwrap().waiting_for.as_deref(),
        Some(WAITING_IMAGE_SMOKE),
        "a pass with an image does not scan the runs again"
    );
    r.svc.cloud_image_wait(true);
    r.svc.cloud_image_wait(false);
    assert_eq!(
        r.svc.get(&a).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD),
        "the move back happens once per transition"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cloud_run_records_the_image_its_job_runs() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a");
    let image = format!("ghcr.io/x/agent@sha256:{}", "a".repeat(64));
    let later = format!("ghcr.io/x/agent@sha256:{}", "b".repeat(64));
    r.svc.note_job_image(&a, "job-a", &image);
    r.svc.note_job_image(&a, "job-a-2", &later);
    let c = r.svc.get(&a).unwrap().cloud.unwrap();
    assert_eq!(c.image, Some(later.clone()), "the newest Job's");
    assert_eq!(c.job_images.get("job-a"), Some(&image));
    assert_eq!(c.job_images.get("job-a-2"), Some(&later));
}
