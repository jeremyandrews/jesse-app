//! The cloud account's Claude usage limit (DJ42): a cloud run whose agent the limit refused is
//! held, not failed; the cloud starts nothing new until the reset, then one probe; a reply lifts
//! the hold. The Studio's own `paused` and the cloud's hold never hold each other's runs. The
//! Job side is faked: what the cloud's watcher hands the record is called directly. Every time
//! is an explicit instant, on tokio's paused clock: nothing sleeps.

use super::*;

/// A fixed "now": 2026-11-30 12:00 UTC.
const NOW: u64 = 1_796_040_000_000;
const HOUR: u64 = 60 * 60 * 1000;

fn rig_wide(s: &Scratch) -> Rig {
    let mut st = settings(s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    rig_with(s, st)
}

/// A queued cloud run, its wait pinned to `at` seconds past a fixed instant.
fn queued_cloud(r: &Rig, slug: &str, at: u64) -> String {
    let id = r
        .svc
        .create_on(&free_in("o/n", slug), Some(CloudPart::default()))
        .unwrap()
        .run_id;
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.queued_at = Some(rfc(1_794_000_000_000 + at * 1000));
    })
    .unwrap();
    id
}

/// A cloud run taken by a cloud slot and named its Job `job`.
fn running_cloud(r: &Rig, s: &Scratch, slug: &str, job: &str, at: u64) -> String {
    let id = queued_cloud(r, slug, at);
    let took = r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap();
    assert_eq!(took.run_id, id);
    r.svc.note_job(&id, job, &format!("jesse/{slug}")).unwrap();
    id
}

fn pushes(r: &Rig) -> Vec<(String, String, String)> {
    lock(&r.rec.pushes).clone()
}

fn inbox(s: &Scratch) -> Vec<String> {
    std::fs::read_dir(s.notes().join("Inbox"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".md"))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_refused_cloud_run_is_held_not_failed_with_one_push_for_the_whole_pause() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    let b = running_cloud(&r, &s, "b", "job-b", 2);
    let before = r.svc.get(&a).unwrap();
    let section = r.svc.section_of(&a).unwrap();
    let reset = NOW + 3 * HOUR;

    let held = r
        .svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .expect("held");
    assert!(held.first);
    let rec = r.svc.get(&a).unwrap();
    assert_eq!(rec, held.record);
    assert_eq!(rec.status, RunStatus::Queued, "held, never failed");
    assert_eq!(rec.waiting_for.as_deref(), Some(WAITING_CLOUD_LIMIT));
    assert_eq!(rec.resume_at, Some(rfc(reset)));
    assert_eq!(rec.error, None);
    assert_eq!(rec.finished_at, None);
    assert_eq!(rec.rounds.len(), 1, "the same round, tried again later");
    assert_eq!(rec.round().unwrap().outcome, Some(RunStatus::Held));
    assert_eq!(rec.round().unwrap().report_path, None);
    assert!(rec.holds_cloud());
    // Its branch and prompt are as they were; the refused Job is set aside, so the next Job is
    // the one a fresh launch would make.
    assert_eq!(rec.branch, before.branch);
    assert_eq!(r.svc.section_of(&a).unwrap(), section);
    let part = rec.cloud.clone().unwrap();
    assert!(part.jobs.is_empty(), "{part:?}");
    assert_eq!(part.limit_refused, vec!["job-a".to_string()]);
    assert_eq!(part.job_name, None);
    assert!(rec.owns_job("job-a"));
    // No failed report: nothing in the Inbox. One push.
    assert!(inbox(&s).is_empty(), "{:?}", inbox(&s));
    assert_eq!(
        pushes(&r),
        vec![(
            CLOUD_PAUSED_TITLE.to_string(),
            cloud_paused_body(1, reset, NOW),
            a.clone()
        )]
    );
    assert_eq!(
        cloud_paused_body(1, reset, NOW),
        format!(
            "1 cloud run(s) held for the Claude usage limit until {}",
            local_clock(reset, NOW)
        )
    );
    // A retried pass over the same Job changes nothing and pushes nothing.
    assert!(r
        .svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .is_none());

    // A Job already running when the hold began is refused too: it joins, with no second push.
    let joined = r
        .svc
        .cloud_held_and_push("job-b", Some(reset), NOW + 60_000)
        .await
        .unwrap()
        .expect("held");
    assert!(!joined.first);
    assert_eq!(joined.held, 2);
    let rb = r.svc.get(&b).unwrap();
    assert_eq!(rb.status, RunStatus::Queued);
    assert_eq!(rb.waiting_for.as_deref(), Some(WAITING_CLOUD_LIMIT));
    assert_eq!(pushes(&r).len(), 1, "{:?}", pushes(&r));
    assert!(inbox(&s).is_empty());
}

#[tokio::test(start_paused = true)]
async fn while_held_no_cloud_job_starts_and_the_studio_and_cloud_holds_stay_apart() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let d = s.notes().join("Projects/drafts");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("any-a.md"), loose("devjob-host: any\n")).unwrap();
    std::fs::write(d.join("studio-b.md"), loose("devjob-host: studio\n")).unwrap();
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    r.svc
        .cloud_held_and_push("job-a", Some(NOW + 2 * HOUR), NOW)
        .await
        .unwrap()
        .unwrap();
    let c = queued_cloud(&r, "c", 3);

    // No new cloud Job: nothing is taken before the reset, and a cloud only run says why.
    assert!(r.svc.take_for_cloud_at(&s.notes(), NOW).is_none());
    assert!(r.svc.cloud_hold_pass());
    let rc = r.svc.get(&c).unwrap();
    assert_eq!(rc.status, RunStatus::Queued);
    assert_eq!(rc.waiting_for.as_deref(), Some(WAITING_CLOUD_LIMIT));

    // A run that may run on either host starts on the Studio; a Studio run is never held by the
    // cloud's hold.
    let any = r
        .svc
        .start(by_draft("Projects/drafts/any-a.md"))
        .await
        .unwrap();
    assert_eq!(any.status, RunStatus::Running);
    assert!(!r.svc.get(&any.run_id).unwrap().on_cloud());
    let studio = r
        .svc
        .start(by_draft("Projects/drafts/studio-b.md"))
        .await
        .unwrap();
    assert_eq!(studio.status, RunStatus::Running);
    assert_ne!(
        r.svc.get(&studio.run_id).unwrap().waiting_for.as_deref(),
        Some("limit")
    );
    assert!(r.svc.get(&a).unwrap().holds_cloud());
}

#[tokio::test(start_paused = true)]
async fn a_studio_pause_never_holds_a_cloud_run() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    // A Studio run paused for the Studio's own usage limit.
    let paused = r.svc.create_on(&free_in("o/n", "p"), None).unwrap().run_id;
    update_run(&r.svc.settings.run_dir(&paused), |x| {
        x.status = RunStatus::Paused;
        x.resume_at = Some(rfc(NOW + 2 * HOUR));
    })
    .unwrap();
    let c = queued_cloud(&r, "c", 1);
    assert!(!r.svc.cloud_hold_pass(), "the cloud's hold is off");
    assert_eq!(r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap().run_id, c);
}

#[tokio::test(start_paused = true)]
async fn at_the_reset_one_probe_starts_and_a_probe_past_the_limit_releases_the_rest() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    let b = running_cloud(&r, &s, "b", "job-b", 2);
    let reset = NOW + 2 * HOUR;
    r.svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .unwrap();
    r.svc
        .cloud_held_and_push("job-b", Some(reset), NOW)
        .await
        .unwrap()
        .unwrap();
    let c = queued_cloud(&r, "c", 3);

    // Before the reset: nothing.
    assert!(r.svc.take_for_cloud_at(&s.notes(), reset - 1).is_none());
    // At the reset: exactly one, the oldest held run, as the probe.
    let probe = r.svc.take_for_cloud_at(&s.notes(), reset).unwrap();
    assert_eq!(probe.run_id, a);
    assert_eq!(probe.status, RunStatus::Running);
    assert!(probe.cloud_limit().unwrap().probe);
    assert_eq!(probe.round().unwrap().outcome, None);
    assert_eq!(probe.round().unwrap().finished_at, None);
    assert!(r.svc.take_for_cloud_at(&s.notes(), reset).is_none());
    assert!(r.svc.take_for_cloud_at(&s.notes(), reset + HOUR).is_none());
    let named = r.svc.note_job(&a, "job-a2", "jesse/a").unwrap();
    // A fresh launch's Job: the run's first, the refused one aside.
    assert_eq!(
        named.cloud.as_ref().unwrap().jobs,
        vec!["job-a2".to_string()]
    );
    assert_eq!(named.rounds.len(), 1);

    // Its agent seen running, then still running five minutes on: past the limit.
    assert!(!r.svc.cloud_probe_seen("job-a2", false, reset + 60_000));
    assert!(!r.svc.cloud_probe_seen("job-a2", true, reset + 60_000));
    assert!(!r.svc.cloud_probe_seen("job-a2", true, reset + 2 * 60_000));
    assert!(r
        .svc
        .cloud_probe_seen("job-a2", true, reset + 60_000 + CLOUD_PROBE_PAST_MS));
    assert!(!r.svc.cloud_hold_pass());
    let ra = r.svc.get(&a).unwrap();
    assert_eq!(ra.status, RunStatus::Running);
    assert_eq!(ra.cloud_limit(), None);
    let rb = r.svc.get(&b).unwrap();
    assert_eq!(rb.cloud_limit(), None);
    assert_eq!(rb.resume_at, None);
    assert_eq!(rb.waiting_for.as_deref(), Some(WAITING_CLOUD));
    assert_eq!(
        r.svc.get(&c).unwrap().waiting_for.as_deref(),
        Some(WAITING_CLOUD)
    );
    // The rest start under the usual rules, in the queue's order.
    let t = reset + HOUR;
    assert_eq!(r.svc.take_for_cloud_at(&s.notes(), t).unwrap().run_id, b);
    assert_eq!(r.svc.take_for_cloud_at(&s.notes(), t).unwrap().run_id, c);
    // No push for the lift, nor for the probe.
    assert_eq!(pushes(&r).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_probe_whose_job_ends_without_a_refusal_releases_the_rest() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    let b = running_cloud(&r, &s, "b", "job-b", 2);
    let reset = NOW + HOUR;
    r.svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .unwrap();
    r.svc
        .cloud_held_and_push("job-b", Some(reset), NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        r.svc.take_for_cloud_at(&s.notes(), reset).unwrap().run_id,
        a
    );
    r.svc.note_job(&a, "job-a2", "jesse/a").unwrap();
    let end = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-a2".into(),
            status: RunStatus::Reported,
            report_path: Some("Inbox/2026-11-30-run-a.md".into()),
            continued_as: None,
            error: None,
            leaks: Vec::new(),
            no_work: false,
            pull_request: None,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .unwrap();
    assert_eq!(end.status, RunStatus::Reported);
    assert_eq!(end.cloud_limit(), None);
    assert_eq!(r.svc.get(&b).unwrap().cloud_limit(), None);
    assert_eq!(
        r.svc.take_for_cloud_at(&s.notes(), reset).unwrap().run_id,
        b
    );
}

#[tokio::test(start_paused = true)]
async fn a_probe_refused_again_extends_the_hold_with_no_new_push() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    let b = running_cloud(&r, &s, "b", "job-b", 2);
    let reset = NOW + HOUR;
    r.svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap()
        .unwrap();
    r.svc
        .cloud_held_and_push("job-b", Some(reset), NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        r.svc.take_for_cloud_at(&s.notes(), reset).unwrap().run_id,
        a
    );
    r.svc.note_job(&a, "job-a2", "jesse/a").unwrap();

    let later = reset + 5 * HOUR;
    let again = r
        .svc
        .cloud_held_and_push("job-a2", Some(later), reset + 10_000)
        .await
        .unwrap()
        .unwrap();
    assert!(!again.first);
    assert_eq!(again.until_ms, later);
    let ra = r.svc.get(&a).unwrap();
    assert_eq!(ra.status, RunStatus::Queued);
    assert_eq!(ra.resume_at, Some(rfc(later)));
    assert!(!ra.cloud_limit().unwrap().probe);
    assert_eq!(
        ra.cloud.as_ref().unwrap().limit_refused,
        vec!["job-a".to_string(), "job-a2".to_string()]
    );
    assert!(ra.cloud.as_ref().unwrap().jobs.is_empty());
    assert_eq!(r.svc.get(&b).unwrap().resume_at, Some(rfc(later)));
    assert_eq!(pushes(&r).len(), 1, "{:?}", pushes(&r));
    // Nothing until the new reset, then one probe again.
    assert!(r.svc.take_for_cloud_at(&s.notes(), later - 1).is_none());
    assert_eq!(
        r.svc.take_for_cloud_at(&s.notes(), later).unwrap().run_id,
        a
    );
    assert!(r.svc.take_for_cloud_at(&s.notes(), later).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_reply_on_a_held_run_lifts_the_hold_and_starts_it() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    running_cloud(&r, &s, "a", "job-a", 1);
    let b = running_cloud(&r, &s, "b", "job-b", 2);
    let reset = now_ms() + 3 * HOUR;
    r.svc
        .cloud_held_and_push("job-a", Some(reset), now_ms())
        .await
        .unwrap()
        .unwrap();
    r.svc
        .cloud_held_and_push("job-b", Some(reset), now_ms())
        .await
        .unwrap()
        .unwrap();
    assert!(r.svc.take_for_cloud(&s.notes()).is_none());

    let out = r
        .svc
        .reply_full_and_pump(&b, "I raised the limit")
        .await
        .unwrap();
    assert_eq!(out.message, None);
    assert_eq!(out.record.status, RunStatus::Queued);
    assert_eq!(out.record.rounds.len(), 1, "a release, not a new round");
    // The replied run starts now, as the probe, before the reset and before the older one.
    let probe = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(probe.run_id, b);
    assert!(probe.cloud_limit().unwrap().probe);
    assert!(r.svc.take_for_cloud(&s.notes()).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_probe_that_fails_for_another_reason_does_not_lift_the_hold() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    let b = running_cloud(&r, &s, "b", "job-b", 2);
    let reset = NOW + HOUR;
    r.svc
        .cloud_held_and_push("job-a", Some(reset), NOW)
        .await
        .unwrap();
    r.svc
        .cloud_held_and_push("job-b", Some(reset), NOW)
        .await
        .unwrap();
    assert_eq!(
        r.svc.take_for_cloud_at(&s.notes(), reset).unwrap().run_id,
        a
    );
    r.svc.note_job(&a, "job-a2", "jesse/a").unwrap();
    assert_eq!(
        r.svc.cloud_hold_probes(),
        Some(HashSet::from(["job-a2".to_string()]))
    );
    // Its setup failed before the agent ran: nothing is known of the limit.
    let end = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-a2".into(),
            status: RunStatus::Failed,
            report_path: Some("Inbox/2026-11-30-run-a.md".into()),
            continued_as: None,
            error: Some("the clone failed".into()),
            leaks: Vec::new(),
            no_work: false,
            pull_request: None,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .unwrap();
    assert_eq!(end.status, RunStatus::Failed);
    let rb = r.svc.get(&b).unwrap();
    assert!(rb.holds_cloud(), "still held");
    assert_eq!(rb.waiting_for.as_deref(), Some(WAITING_CLOUD_LIMIT));
    assert_eq!(r.svc.cloud_hold_probes(), Some(HashSet::new()));
    // The next held run is the probe now, alone.
    let next = r.svc.take_for_cloud_at(&s.notes(), reset).unwrap();
    assert_eq!(next.run_id, b);
    assert!(next.cloud_limit().unwrap().probe);
}

#[tokio::test(start_paused = true)]
async fn a_reply_releases_its_run_ahead_of_older_held_runs_already_due() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    let b = running_cloud(&r, &s, "b", "job-b", 2);
    r.svc
        .cloud_held_and_push("job-a", None, now_ms())
        .await
        .unwrap();
    r.svc
        .cloud_held_and_push("job-b", None, now_ms())
        .await
        .unwrap();
    // The reset passed while no slot was free: both are due.
    for id in [&a, &b] {
        update_run(&r.svc.settings.run_dir(id), |x| {
            x.resume_at = Some(rfc(now_ms() - HOUR))
        })
        .unwrap();
    }
    r.svc.reply_full_and_pump(&b, "raised").await.unwrap();
    let probe = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(probe.run_id, b, "the run replied to, not the older one");
    assert!(!probe.cloud_limit().unwrap().released);
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_hold_whose_record_cannot_be_written_is_an_error_and_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig_wide(&s);
    let a = running_cloud(&r, &s, "a", "job-a", 1);
    let dir = r.svc.settings.run_dir(&a);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let res = r
        .svc
        .cloud_held_and_push("job-a", Some(NOW + HOUR), NOW)
        .await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(res.is_err(), "{res:?}");
    assert_eq!(r.svc.get(&a).unwrap().status, RunStatus::Running);
    assert!(pushes(&r).is_empty());
    // The next pass holds it.
    let held = r
        .svc
        .cloud_held_and_push("job-a", Some(NOW + HOUR), NOW)
        .await
        .unwrap()
        .expect("held");
    assert!(held.first);
    assert_eq!(held.record.status, RunStatus::Queued);
}
