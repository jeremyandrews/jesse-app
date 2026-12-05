//! The strand turn that says a run started (DJ58): sent once per run, when its first round
//! actually starts (on the Studio, when the runner's job launches; on the cloud, when its Job's
//! pod is seen running), never when the run is only created or queued. A persisted flag on the
//! record (`start_turn`) keeps a restart from repeating or losing it.

use super::*;

/// The start turn of `id`, exactly as the vault reads it.
fn start_of(id: &str) -> String {
    start_turn_text(id, "GD5", "Gd")
}

fn turns(r: &Rig) -> Vec<String> {
    lock(&r.rec.turns).clone()
}

/// The start turns among everything `r` sent.
fn start_turns(r: &Rig) -> Vec<String> {
    turns(r)
        .into_iter()
        .filter(|t| t.contains(" started for "))
        .collect()
}

/// GD5's draft as one the cloud runs.
fn cloud_draft(s: &Scratch) {
    let body = format!("Some context.\n\n## PROMPT\n{SECTION}");
    std::fs::write(
        s.notes().join("Projects/drafts/gd5-prompt.md"),
        draft("GD5", "devjob-repo: o/n\ndevjob-host: cloud\n", &body),
    )
    .unwrap();
}

/// A rig whose Studio slots never fill, for the cloud's tests.
fn rig_wide(s: &Scratch) -> Rig {
    let mut st = settings(s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    rig_with(s, st)
}

/// The record on disk as a bridge from before 0.245.0 wrote it: no `start_turn`.
fn as_before(r: &Rig, id: &str) {
    let path = r.svc.settings.run_dir(id).join(RUN_JSON);
    let mut v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("start_turn");
    std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    assert!(read_run(&r.svc.settings.run_dir(id))
        .unwrap()
        .start_turn
        .is_none());
}

// ---- the Studio ------------------------------------------------------------------------------

#[tokio::test]
async fn a_studio_run_behind_a_busy_repo_slot_sends_its_start_turn_only_when_it_launches() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    assert_eq!(r.svc.settings.max_per_repo, 1);
    let first = r.svc.start(item("GD5")).await.unwrap();
    assert_eq!(first.status, RunStatus::Running);
    let queued = r
        .svc
        .start(StartRequest {
            again: true,
            ..item("GD5")
        })
        .await
        .unwrap();
    assert_eq!(queued.run_id, "GD5b");
    // The tool's answer is at once, and still says why it waits.
    assert_eq!(queued.status, RunStatus::Queued);
    assert_eq!(queued.waiting_for.as_deref(), Some("repo o/n"));
    assert_eq!(start_turns(&r), vec![start_of("GD5")]);
    // GD5 ends; its slot goes to GD5b, which now starts and says so, once.
    finish_round(&r, "GD5", 0, Some("done\n"), "");
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("GD5b").unwrap().status, RunStatus::Running);
    assert_eq!(start_turns(&r), vec![start_of("GD5"), start_of("GD5b")]);
    r.svc.pass(now_ms()).await;
    assert_eq!(start_turns(&r), vec![start_of("GD5"), start_of("GD5b")]);
}

#[tokio::test]
async fn a_studio_run_that_starts_at_once_sends_one_start_turn_after_its_round_launches() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    assert_eq!(*lock(&r.launcher.bootstrapped), vec![test_label("GD5")]);
    assert_eq!(turns(&r), vec![start_of("GD5")]);
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.start_turn, Some(StartTurn::Sent));
    assert!(rec.round().unwrap().started_at.is_some());
}

#[tokio::test]
async fn a_studio_run_whose_runner_never_launches_sends_no_start_turn() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.runner = s.base.join("no-such-runner");
    let r = rig_with(&s, st);
    r.svc.start(item("GD5")).await.unwrap();
    assert!(lock(&r.launcher.bootstrapped).is_empty());
    assert!(start_turns(&r).is_empty(), "{:?}", turns(&r));
}

#[tokio::test]
async fn a_studio_run_cancelled_or_closed_while_queued_never_sends_a_start_turn() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    let again = || StartRequest {
        again: true,
        ..item("GD5")
    };
    let b = r.svc.start(again()).await.unwrap().run_id;
    let c = r.svc.start(again()).await.unwrap().run_id;
    assert_eq!(r.svc.get(&b).unwrap().status, RunStatus::Queued);
    assert_eq!(r.svc.get(&c).unwrap().status, RunStatus::Queued);
    assert_eq!(
        r.svc.cancel_and_wake(&b).await.unwrap().status,
        RunStatus::Cancelled
    );
    // A queued run cannot be closed: it stays queued, and says nothing yet.
    assert!(r.svc.close(&c, None).is_err());
    assert_eq!(r.svc.get(&c).unwrap().status, RunStatus::Queued);
    r.svc.cancel_and_wake(&c).await.unwrap();
    finish_round(&r, "GD5", 0, Some("done\n"), "");
    r.svc.pass(now_ms()).await;
    r.svc.pass(now_ms()).await;
    assert_eq!(start_turns(&r), vec![start_of("GD5")]);
}

#[tokio::test]
async fn a_reply_round_never_sends_a_second_start_turn() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    finish_round(&r, "GD5", 0, Some("NEEDS YOU: main or release?\n"), "");
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("GD5").unwrap().status, RunStatus::NeedsYou);
    let rec = r.svc.reply_and_pump("GD5", "main").await.unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(lock(&r.launcher.bootstrapped).len(), 2);
    assert_eq!(start_turns(&r), vec![start_of("GD5")]);
}

// ---- the cloud -------------------------------------------------------------------------------

#[tokio::test]
async fn a_cloud_run_sends_its_start_turn_when_its_job_runs_not_when_created_or_taken() {
    let s = Scratch::new();
    vault_fixture(&s);
    cloud_draft(&s);
    let r = rig_wide(&s);
    let started = r
        .svc
        .start_on(item("GD5"), Some(CloudPart::default()))
        .await
        .unwrap();
    assert_eq!(started.status, RunStatus::Queued);
    assert_eq!(started.waiting_for.as_deref(), Some(WAITING_CLOUD));
    assert!(turns(&r).is_empty(), "queued: {:?}", turns(&r));
    // A cloud slot takes it and makes its Job: the pod is not running yet.
    assert_eq!(
        r.svc.take_for_cloud(&s.notes()).unwrap().run_id,
        started.run_id
    );
    r.svc.note_job("GD5", "job-1", "jesse/gd5").unwrap();
    r.svc.cloud_job_started("GD5").await;
    assert!(turns(&r).is_empty(), "taken: {:?}", turns(&r));
    // The watcher sees its pod running: now it has started, once.
    r.svc.cloud_job_running("job-1").await;
    assert_eq!(turns(&r), vec![start_of("GD5")]);
    r.svc.cloud_job_running("job-1").await;
    assert_eq!(turns(&r), vec![start_of("GD5")]);
    // A Job no run owns says nothing.
    r.svc.cloud_job_running("job-other").await;
    assert_eq!(turns(&r), vec![start_of("GD5")]);
}

#[tokio::test]
async fn a_cloud_run_cancelled_while_queued_never_sends_a_start_turn() {
    let s = Scratch::new();
    vault_fixture(&s);
    cloud_draft(&s);
    let r = rig_wide(&s);
    r.svc
        .start_on(item("GD5"), Some(CloudPart::default()))
        .await
        .unwrap();
    assert_eq!(
        r.svc.cancel_and_wake("GD5").await.unwrap().status,
        RunStatus::Cancelled
    );
    assert!(r.svc.take_for_cloud(&s.notes()).is_none());
    r.svc.cloud_job_running("job-1").await;
    assert!(turns(&r).is_empty(), "{:?}", turns(&r));
}

#[tokio::test(start_paused = true)]
async fn a_cloud_runs_held_and_continued_rounds_never_send_a_second_start_turn() {
    const NOW: u64 = 1_796_040_000_000;
    let s = Scratch::new();
    vault_fixture(&s);
    cloud_draft(&s);
    let r = rig_wide(&s);
    r.svc
        .start_on(item("GD5"), Some(CloudPart::default()))
        .await
        .unwrap();
    r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap();
    r.svc.note_job("GD5", "job-1", "jesse/gd5").unwrap();
    r.svc.cloud_job_running("job-1").await;
    assert_eq!(turns(&r), vec![start_of("GD5")]);
    // The usage limit holds its first round; at the reset it is tried again on a new Job.
    let reset = NOW + 60 * 60 * 1000;
    r.svc
        .cloud_held("job-1", Some(reset), NOW)
        .unwrap()
        .expect("held");
    assert_eq!(r.svc.get("GD5").unwrap().status, RunStatus::Queued);
    assert_eq!(
        r.svc.take_for_cloud_at(&s.notes(), reset).unwrap().run_id,
        "GD5"
    );
    r.svc.note_job("GD5", "job-2", "jesse/gd5").unwrap();
    r.svc.cloud_job_running("job-2").await;
    assert_eq!(turns(&r), vec![start_of("GD5")]);
    // Capped, it continues as the same record's next round on another Job.
    let cap = CloudEnd {
        job: "job-2".into(),
        status: RunStatus::Failed,
        report_path: Some("Inbox/2026-11-27-run-GD5.md".into()),
        continued_as: Some("job-3".into()),
        error: None,
        leaks: Vec::new(),
        no_work: false,
    };
    assert_eq!(r.svc.cloud_ended(&cap).unwrap().status, RunStatus::Running);
    r.svc.cloud_job_running("job-3").await;
    assert_eq!(start_turns(&r), vec![start_of("GD5")]);
}

// ---- records from before the flag, across a restart ------------------------------------------

#[tokio::test]
async fn an_old_record_already_started_sends_nothing_more_after_a_restart() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    {
        let r = rig(&s);
        r.svc.start(item("GD5")).await.unwrap();
        finish_round(&r, "GD5", 0, Some("NEEDS YOU: main or release?\n"), "");
        r.svc.pass(now_ms()).await;
        assert_eq!(r.svc.get("GD5").unwrap().status, RunStatus::NeedsYou);
        as_before(&r, "GD5");
    }
    // The bridge restarts on the old record; Jeremy's reply starts round 2.
    let r = rig(&s);
    r.svc.pass(now_ms()).await;
    let rec = r.svc.reply_and_pump("GD5", "main").await.unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.rounds.len(), 2);
    assert!(start_turns(&r).is_empty(), "{:?}", turns(&r));
}

#[tokio::test]
async fn an_old_record_still_queued_sends_its_start_turn_when_it_starts_after_a_restart() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    {
        let r = rig(&s);
        r.svc.start(item("GD5")).await.unwrap();
        let b = r
            .svc
            .start(StartRequest {
                again: true,
                ..item("GD5")
            })
            .await
            .unwrap();
        assert_eq!(b.status, RunStatus::Queued);
        finish_round(&r, "GD5", 0, Some("done\n"), "");
        as_before(&r, "GD5");
        as_before(&r, "GD5b");
    }
    let r = rig(&s);
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("GD5b").unwrap().status, RunStatus::Running);
    r.svc.pass(now_ms()).await;
    assert_eq!(start_turns(&r), vec![start_of("GD5b")]);
}

#[tokio::test]
async fn an_old_cloud_record_already_running_sends_nothing_when_its_pod_is_seen() {
    let s = Scratch::new();
    vault_fixture(&s);
    cloud_draft(&s);
    let r = rig_wide(&s);
    r.svc
        .start_on(item("GD5"), Some(CloudPart::default()))
        .await
        .unwrap();
    r.svc.take_for_cloud(&s.notes()).unwrap();
    r.svc.note_job("GD5", "job-1", "jesse/gd5").unwrap();
    as_before(&r, "GD5");
    lock(&r.rec.turns).clear();
    let r2 = rig_wide(&s);
    r2.svc.cloud_job_running("job-1").await;
    assert!(turns(&r2).is_empty(), "{:?}", turns(&r2));
}

#[test]
fn the_start_turn_keeps_its_exact_words() {
    assert_eq!(
        start_turn_text("GD5b", "GD5", "Gd"),
        "Run GD5b started for GD5 in Strands/Gd."
    );
}

#[test]
fn the_flag_is_bookkeeping_and_not_on_the_apps_wire() {
    let rec = RunRecord {
        run_id: "X1".into(),
        start_turn: Some(StartTurn::Due),
        ..RunRecord::default()
    };
    let disk = serde_json::to_value(&rec).unwrap();
    assert_eq!(disk["start_turn"], "due");
    assert!(run_json(&rec).get("start_turn").is_none());
}
