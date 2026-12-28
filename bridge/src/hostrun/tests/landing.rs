//! The land sweep (DJ64): a run that merges its own pull request and ended with it open and
//! unmerged gets an automatic land round ([`AUTO_LAND`]) from the watcher, up to
//! [`LAND_ROUND_CAP`] in a row, then needs Jeremy. Incident 2026-12-01 to 2026-12-09: about 25
//! trovato cloud runs sat `reported` with open pull requests and nothing rounded them again.
//!
//! The forge is faked ([`FakeForge`]): each pull request's landing state and each base branch's
//! head are what the test says. A cloud run's Job is faked as in `cloud_queue.rs`: a cloud slot
//! takes the run, the Job is named, and its end is handed to [`HostRuns::cloud_ended`].

use super::*;
use crate::hostrun::land::{land_rounds_used, run_pull_url};
use crate::hostrun::sys::{CiVerdict, Mergeable, PullLanding};

const M1: &str = "1111111111111111111111111111111111111111";
const M2: &str = "2222222222222222222222222222222222222222";
const HEAD: &str = "abababababababababababababababababababab";

fn url(n: u64) -> String {
    format!("https://github.com/o/n/pull/{n}")
}

fn pull(state: PrState, ci: CiVerdict, mergeable: Mergeable) -> PullLanding {
    PullLanding {
        state,
        draft: true,
        mergeable,
        head_sha: Some(HEAD.into()),
        head_ref: None,
        cross_repository: false,
        base: "main".into(),
        ci,
        failing_checks: Vec::new(),
        unfinished: ci == CiVerdict::Pending,
        title: None,
        body: None,
        merged_at: (state == PrState::Merged).then(|| "2026-12-09T10:00:00Z".to_string()),
        merge_commit: (state == PrState::Merged).then(|| "c0ffee".to_string()),
    }
}

fn open(ci: CiVerdict) -> PullLanding {
    pull(PrState::Open, ci, Mergeable::Mergeable)
}

fn set_pull(r: &Rig, n: u64, p: PullLanding) {
    lock(&r.forge.landings).insert(url(n), Ok(p));
}

fn set_main(r: &Rig, sha: &str) {
    lock(&r.forge.heads).insert("o/n main".into(), sha.into());
}

fn asks(r: &Rig, n: u64) -> usize {
    lock(&r.forge.landing_asks)
        .iter()
        .filter(|u| **u == url(n))
        .count()
}

fn pushes(r: &Rig) -> Vec<(String, String, String)> {
    lock(&r.rec.pushes).clone()
}

/// One watcher pass at `now`, then every land check it started, answered.
async fn step(r: &Rig, now: u64) {
    r.svc.pass(now).await;
    r.svc.land_checks_settled().await;
    r.svc.merge_checks_settled().await;
}

fn rig_wide(s: &Scratch) -> Rig {
    let mut st = settings(s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    rig_with(s, st)
}

/// A cloud run on `repo` that asked to merge (`merge`), taken by a cloud slot and running its
/// first Job, its branch pushed to the local origin when the repository is `o/n`.
fn cloud_run(
    r: &Rig,
    s: &Scratch,
    repo: &str,
    slug: &str,
    merge: bool,
    prio: Option<Priority>,
) -> String {
    let req = StartRequest {
        merge: Some(merge),
        priority: prio,
        ..free_in(repo, slug)
    };
    let part = CloudPart {
        merge: Some(merge),
        ..CloudPart::default()
    };
    let id = r.svc.create_on(&req, Some(part)).unwrap().run_id;
    let taken = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(taken.run_id, id);
    let branch = format!("jesse/{slug}");
    r.svc
        .note_job(&id, &format!("job-{slug}-1"), &branch)
        .unwrap();
    if repo == "o/n" {
        // The Job pushed its branch: `main`'s commit under the branch's name is enough here.
        let remote = s.base.join("remote/o/n.git");
        sh(
            &s.base.join("seed"),
            &[
                "push",
                "-q",
                &remote.to_string_lossy(),
                &format!("HEAD:refs/heads/{branch}"),
            ],
        );
    }
    id
}

/// The run's current Job ends `reported`, its report naming pull request `n`.
fn end_job(r: &Rig, id: &str, n: u64) {
    let rec = r.svc.get(id).unwrap();
    lock(&r.forge.heads_of).insert(url(n), rec.branch.clone());
    let job = rec.cloud.as_ref().unwrap().job_name.clone().unwrap();
    let end = CloudEnd {
        job,
        status: RunStatus::Reported,
        report_path: Some(format!("Inbox/2026-12-09-{id}-{}.md", rec.rounds.len())),
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: Some(url(n)),
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    };
    let after = r.svc.cloud_ended(&end).unwrap();
    assert_eq!(after.status, RunStatus::Reported, "{after:?}");
}

/// A cloud slot takes the run's queued round as its next Job, and that Job ends `reported`
/// naming pull request `n`.
fn run_round(r: &Rig, s: &Scratch, id: &str, n: u64) {
    let taken = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(taken.run_id, id);
    let job = format!("job-{id}-{}", taken.rounds.len());
    r.svc.note_job(id, &job, &taken.branch).unwrap();
    end_job(r, id, n);
}

fn last_round(r: &Rig, id: &str) -> Round {
    r.svc.get(id).unwrap().round().unwrap().clone()
}

fn rounds(r: &Rig, id: &str) -> usize {
    r.svc.get(id).unwrap().rounds.len()
}

/// The incident: a cloud run that merges ended `reported`, its pull request open and red.
async fn red_cloud_run(s: &Scratch, prio: Option<Priority>) -> (Rig, String) {
    remote_fixture(s);
    vault_fixture(s);
    let r = rig_wide(s);
    set_main(&r, M1);
    set_pull(&r, 7, open(CiVerdict::Red));
    let id = cloud_run(&r, s, "o/n", "red", true, prio);
    end_job(&r, &id, 7);
    (r, id)
}

// ---- THE INCIDENT ------------------------------------------------------------------------------

#[tokio::test]
async fn a_merging_cloud_run_left_red_gets_a_land_round_at_its_own_priority() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, Some(Priority::High)).await;
    let rec = r.svc.get(&id).unwrap();
    assert!(
        rec.landing
            .as_ref()
            .is_some_and(|l| l.due && l.url == url(7)),
        "the round's end marks it due: {:?}",
        rec.landing
    );
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.priority, Priority::High);
    assert_eq!(rec.rounds.len(), 2);
    let round = rec.round().unwrap();
    assert_eq!(round.auto.as_deref(), Some(AUTO_LAND));
    let text = round.text.as_deref().unwrap();
    assert!(
        text.starts_with("First run `git fetch origin` and merge `origin/main` into this branch"),
        "{text}"
    );
    assert!(
        text.contains("CI is red on the pull request's head"),
        "{text}"
    );
    assert!(text.contains("This Job pushes, waits for CI"), "{text}");
    assert_eq!(land_rounds_used(&rec), 1);
    let l = rec.landing.unwrap();
    assert_eq!(l.base_sha.as_deref(), Some(M1));
    assert!(!l.due);
    // A cloud land round answers: its Job merges at green.
    let job = crate::devjob::cloud::record_job(
        &rec_for_job(&r, &id),
        "Do it.",
        crate::devjob::cloud::MergeDecision::AtGreen,
        crate::devjob::Agent::Claude,
        120,
        None,
        &[],
    )
    .unwrap();
    assert_eq!(job.review, Some(crate::devjob::cloud::ReviewMode::Answer));
    // The served run carries the landing.
    let v = run_json(&r.svc.get(&id).unwrap());
    assert_eq!(v["landing"]["rounds_used"], 1);
    assert_eq!(v["landing"]["round_cap"], LAND_ROUND_CAP);
    assert_eq!(v["landing"]["verdict"], "red");
    assert!(
        v["landing"]["next_check_at"].is_null(),
        "no check while its land round is queued"
    );
}

fn rec_for_job(r: &Rig, id: &str) -> RunRecord {
    r.svc.get(id).unwrap()
}

#[tokio::test]
async fn a_green_mergeable_pull_request_gets_a_land_round_to_merge() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    set_pull(&r, 7, open(CiVerdict::Green));
    step(&r, now_ms()).await;
    let round = last_round(&r, &id);
    assert_eq!(round.auto.as_deref(), Some(AUTO_LAND));
    let text = round.text.unwrap();
    assert!(text.starts_with("First run `git fetch origin`"), "{text}");
    assert!(
        text.contains("CI is green on the pull request's head"),
        "{text}"
    );
}

#[tokio::test]
async fn a_conflicting_pull_request_gets_a_land_round_to_merge_main_and_resolve() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    set_pull(
        &r,
        7,
        pull(PrState::Open, CiVerdict::Red, Mergeable::Conflicting),
    );
    step(&r, now_ms()).await;
    let round = last_round(&r, &id);
    assert_eq!(round.auto.as_deref(), Some(AUTO_LAND));
    let text = round.text.unwrap();
    assert!(text.starts_with("First run `git fetch origin`"), "{text}");
    assert!(
        text.contains("The pull request conflicts with `origin/main`: resolve every conflict"),
        "{text}"
    );
}

#[tokio::test]
async fn a_pending_pull_request_waits_and_is_asked_again_after_the_interval() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    set_pull(&r, 7, open(CiVerdict::Pending));
    let t0 = now_ms();
    step(&r, t0).await;
    assert_eq!(rounds(&r, &id), 1);
    assert_eq!(r.svc.get(&id).unwrap().status, RunStatus::Reported);
    assert_eq!(asks(&r, 7), 1);
    let l = r.svc.get(&id).unwrap().landing.unwrap();
    assert_eq!(l.verdict.as_deref(), Some("pending"));
    assert!(!l.due);
    // Inside the interval: not even asked.
    step(&r, t0 + 60_000).await;
    step(&r, t0 + LAND_CHECK_EVERY_MS - 1).await;
    assert_eq!(asks(&r, 7), 1);
    // After it: asked again, and still nothing queued.
    step(&r, t0 + LAND_CHECK_EVERY_MS).await;
    assert_eq!(asks(&r, 7), 2);
    assert_eq!(rounds(&r, &id), 1);
}

#[tokio::test]
async fn red_again_from_the_same_main_waits_until_main_moves_or_the_red_wait_passes() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    let t0 = now_ms();
    step(&r, t0).await;
    assert_eq!(rounds(&r, &id), 2, "the first land round, from M1");
    // The land round ran and still ended red, `main` still at M1.
    run_round(&r, &s, &id, 7);
    let t1 = now_ms();
    step(&r, t1).await;
    step(&r, t1 + LAND_CHECK_EVERY_MS).await;
    step(&r, t1 + 2 * LAND_CHECK_EVERY_MS).await;
    assert_eq!(rounds(&r, &id), 2, "red from the same main waits");
    assert_eq!(r.svc.get(&id).unwrap().status, RunStatus::Reported);
    // `main` moves (a CI fix merged): the next check rounds it at once.
    set_main(&r, M2);
    step(&r, t1 + 3 * LAND_CHECK_EVERY_MS).await;
    assert_eq!(rounds(&r, &id), 3);
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.round().unwrap().auto.as_deref(), Some(AUTO_LAND));
    assert_eq!(rec.landing.as_ref().unwrap().base_sha.as_deref(), Some(M2));
    // That round ends red too, `main` still at M2: only once the red wait has passed.
    run_round(&r, &s, &id, 7);
    let t2 = now_ms();
    step(&r, t2 + LAND_RED_WAIT_MS - LAND_CHECK_EVERY_MS).await;
    assert_eq!(rounds(&r, &id), 3);
    step(&r, t2 + LAND_RED_WAIT_MS + 1000).await;
    assert_eq!(rounds(&r, &id), 4);
}

#[tokio::test]
async fn four_land_rounds_then_needs_you_with_one_alert_then_hourly_digests_and_a_reply_resets_the_count(
) {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    // Conflicting every time: no red wait in the way.
    set_pull(
        &r,
        7,
        pull(PrState::Open, CiVerdict::Red, Mergeable::Conflicting),
    );
    let mut t = now_ms();
    for n in 1..=LAND_ROUND_CAP {
        step(&r, t).await;
        let rec = r.svc.get(&id).unwrap();
        assert_eq!(rec.status, RunStatus::Queued, "land round {n}");
        assert_eq!(land_rounds_used(&rec), n);
        run_round(&r, &s, &id, 7);
        t += LAND_CHECK_EVERY_MS;
    }
    let before = pushes(&r).len();
    step(&r, t).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(
        rec.rounds.len() as u32,
        1 + LAND_ROUND_CAP,
        "nothing queued"
    );
    let line = rec.landing.as_ref().unwrap().stopped.clone().unwrap();
    assert!(
        line.starts_with("NEEDS YOU: https://github.com/o/n/pull/7"),
        "{line}"
    );
    assert!(line.contains("conflicting"), "{line}");
    assert!(line.contains("4 automatic land rounds"), "{line}");
    let p = pushes(&r);
    assert_eq!(p.len(), before + 1, "{p:?}");
    assert_eq!(p[before].0, "Run stuck");
    assert_eq!(
        p[before].1,
        format!(
            "Work in o/n ({id}) · {} · just now · no round running · cloud · {}",
            line.replace(&url(7), "the pull request"),
            url(7)
        )
    );
    // No second cap alert. Only the hourly digest can follow.
    step(&r, t + LAND_CHECK_EVERY_MS).await;
    assert_eq!(pushes(&r).len(), before + 1);
    step(&r, t + LAND_RED_WAIT_MS * 2).await;
    assert_eq!(rounds(&r, &id) as u32, 1 + LAND_ROUND_CAP);
    assert_eq!(pushes(&r).len(), before + 2);
    assert_eq!(pushes(&r)[before + 1].0, "Stuck runs");
    assert_eq!(
        pushes(&r)[before + 1].1,
        p[before].1.replace("just now", "12h")
    );
    // Jeremy replies: a round that is not `land`, which resets the count.
    r.svc
        .reply(&id, "Merge main by hand and look again.")
        .unwrap();
    run_round(&r, &s, &id, 7);
    assert_eq!(land_rounds_used(&r.svc.get(&id).unwrap()), 0);
    step(&r, t + LAND_RED_WAIT_MS * 3).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.round().unwrap().auto.as_deref(), Some(AUTO_LAND));
    assert_eq!(land_rounds_used(&rec), 1);
}

#[tokio::test]
async fn six_runs_on_one_repository_land_three_at_a_time_oldest_pull_request_first() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig_wide(&s);
    set_main(&r, M1);
    // Created newest pull request first, so creation order is not what decides.
    let mut ids = Vec::new();
    for n in (11..=16).rev() {
        set_pull(&r, n, open(CiVerdict::Red));
        let id = cloud_run(&r, &s, "o/n", &format!("six-{n}"), true, None);
        end_job(&r, &id, n);
        ids.push((n, id));
    }
    ids.sort();
    let landing = |r: &Rig| -> Vec<u64> {
        ids.iter()
            .filter(|(_, id)| {
                let x = r.svc.get(id).unwrap();
                !x.status.is_finished() && x.round().unwrap().auto.as_deref() == Some(AUTO_LAND)
            })
            .map(|(n, _)| *n)
            .collect()
    };
    let t = now_ms();
    step(&r, t).await;
    assert_eq!(landing(&r), vec![11, 12, 13]);
    step(&r, t + LAND_CHECK_EVERY_MS).await;
    assert_eq!(
        landing(&r),
        vec![11, 12, 13],
        "never more than three at once"
    );
    // The first three land: their rounds end, their pull requests merged.
    // Whichever order the cloud takes them in, each ends naming its own pull request.
    for _ in 0..3 {
        let taken = r.svc.take_for_cloud(&s.notes()).unwrap();
        let n = ids
            .iter()
            .find(|(_, id)| *id == taken.run_id)
            .map(|(n, _)| *n)
            .unwrap();
        assert!((11..=13).contains(&n), "{n}");
        set_pull(
            &r,
            n,
            pull(PrState::Merged, CiVerdict::Green, Mergeable::Unknown),
        );
        r.svc
            .note_job(
                &taken.run_id,
                &format!("job-{}-2", taken.run_id),
                &taken.branch,
            )
            .unwrap();
        end_job(&r, &taken.run_id, n);
        assert_eq!(
            r.svc.get(&taken.run_id).unwrap().landing.unwrap().url,
            url(n)
        );
    }
    step(&r, t + 2 * LAND_CHECK_EVERY_MS).await;
    step(&r, t + 2 * LAND_CHECK_EVERY_MS + 15_000).await;
    assert_eq!(landing(&r), vec![14, 15, 16]);
    for (n, id) in &ids[..3] {
        let l = r.svc.get(id).unwrap().landing.unwrap();
        assert!(
            l.ended.as_deref().is_some_and(|e| e.starts_with("merged")),
            "{n}: {l:?}"
        );
    }
}

// ---- NEVER SWEPT ---------------------------------------------------------------------------------

#[tokio::test]
async fn runs_that_do_not_merge_are_never_swept() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig_wide(&s);
    set_main(&r, M1);
    // A cloud run that did not ask to merge.
    set_pull(&r, 21, open(CiVerdict::Red));
    let no = cloud_run(&r, &s, "o/n", "no-merge", false, None);
    end_job(&r, &no, 21);
    // Cloud runs on the deny list that asked to merge.
    lock(&r.forge.landings).insert(
        "https://github.com/tag1consulting/goose/pull/3".into(),
        Ok(open(CiVerdict::Red)),
    );
    let goose = cloud_run(&r, &s, "tag1consulting/goose", "goose", true, None);
    let scolta = cloud_run(&r, &s, "tag1consulting/scolta-x", "scolta", true, None);
    for (id, u) in [
        (&goose, "https://github.com/tag1consulting/goose/pull/3"),
        (&scolta, "https://github.com/tag1consulting/scolta-x/pull/4"),
    ] {
        let rec = r.svc.get(id).unwrap();
        let end = CloudEnd {
            job: rec.cloud.unwrap().job_name.unwrap(),
            status: RunStatus::Reported,
            report_path: Some(format!("Inbox/{id}.md")),
            continued_as: None,
            error: None,
            leaks: Vec::new(),
            no_work: false,
            pull_request: Some(u.into()),
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        };
        r.svc.cloud_ended(&end).unwrap();
    }
    // A Studio run whose recorded decision is not to merge.
    let studio = r
        .svc
        .start(free_in("o/n", "studio-no"))
        .await
        .unwrap()
        .run_id;
    assert!(!r.svc.get(&studio).unwrap().merges);
    set_pull(&r, 22, open(CiVerdict::Red));
    finish_round(
        &r,
        &studio,
        0,
        Some("Done: https://github.com/o/n/pull/22\n"),
        "",
    );
    let t = now_ms();
    step(&r, t).await;
    step(&r, t + LAND_CHECK_EVERY_MS).await;
    for id in [&no, &goose, &scolta, &studio] {
        let rec = r.svc.get(id).unwrap();
        assert_eq!(rec.status, RunStatus::Reported, "{id}");
        assert!(rec.landing.is_none(), "{id}: {:?}", rec.landing);
        assert!(rec.round().unwrap().auto.is_none(), "{id}");
    }
    assert!(lock(&r.forge.landing_asks).is_empty());
}

/// A merging cloud run left red, then `change` applied to its record before any pass.
async fn swept_after(s: &Scratch, change: impl FnOnce(&mut RunRecord)) -> (Rig, String) {
    let (r, id) = red_cloud_run(s, None).await;
    update_run(&r.svc.settings.run_dir(&id), change).unwrap();
    let t = now_ms();
    step(&r, t).await;
    step(&r, t + LAND_CHECK_EVERY_MS).await;
    (r, id)
}

fn not_swept(r: &Rig, id: &str) {
    let rec = r.svc.get(id).unwrap();
    assert_eq!(rec.rounds.len(), 1, "{:?}", rec.round());
    assert_eq!(asks(r, 7), 0);
}

#[tokio::test]
async fn a_run_jeremy_closed_is_never_swept() {
    let s = Scratch::new();
    let (r, id) = swept_after(&s, |x| {
        x.status = RunStatus::Closed;
        x.closed_reason = Some(CLOSED_BY_JEREMY.into());
    })
    .await;
    not_swept(&r, &id);
}

#[tokio::test]
async fn a_run_jeremy_archived_is_never_swept() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    r.svc.archive(&id).unwrap();
    assert_eq!(
        r.svc.get(&id).unwrap().archived_reason.as_deref(),
        Some(ARCHIVED_BY_JEREMY)
    );
    step(&r, now_ms()).await;
    not_swept(&r, &id);
}

#[tokio::test]
async fn a_run_whose_item_is_ticked_is_never_swept() {
    let s = Scratch::new();
    let (r, id) = swept_after(&s, |x| {
        x.strand = Some("Gd".into());
        x.item_id = Some("GD6".into());
    })
    .await;
    not_swept(&r, &id);
}

#[tokio::test]
async fn a_run_superseded_by_a_newer_run_of_its_item_is_never_swept() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    let newer = r
        .svc
        .create_on(&free_in("o/n", "newer"), Some(CloudPart::default()))
        .unwrap()
        .run_id;
    for x in [&id, &newer] {
        update_run(&r.svc.settings.run_dir(x), |y| {
            y.strand = Some("Gd".into());
            y.item_id = Some("GD5".into());
        })
        .unwrap();
    }
    update_run(&r.svc.settings.run_dir(&newer), |y| {
        y.created_at = rfc(now_ms() + 60_000);
    })
    .unwrap();
    step(&r, now_ms()).await;
    not_swept(&r, &id);
}

#[tokio::test]
async fn a_run_held_for_its_review_is_never_swept() {
    let s = Scratch::new();
    let (r, id) = swept_after(&s, |x| {
        x.reviewers = vec!["codex".into()];
    })
    .await;
    assert!(r.svc.get(&id).unwrap().held_for_review());
    not_swept(&r, &id);
}

async fn never_swept_while(status: RunStatus) {
    let s = Scratch::new();
    let (r, id) = swept_after(&s, |x| x.status = status).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 1, "{status:?}");
    assert_eq!(asks(&r, 7), 0, "{status:?}");
}

#[tokio::test]
async fn a_queued_run_is_never_swept() {
    never_swept_while(RunStatus::Queued).await;
}

#[tokio::test]
async fn a_running_run_is_never_swept() {
    never_swept_while(RunStatus::Running).await;
}

#[tokio::test]
async fn an_awaiting_merge_run_is_never_swept() {
    never_swept_while(RunStatus::AwaitingMerge).await;
}

#[tokio::test]
async fn a_reviewing_run_is_never_swept() {
    // By the rule itself: a pass would first let the review step settle a record that holds no
    // review, which is not a state a real review leaves.
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.status = RunStatus::Reviewing
    })
    .unwrap();
    let runs = r.svc.runs();
    let i = runs.iter().position(|(_, x)| x.run_id == id).unwrap();
    assert!(!r.svc.land_eligible(&runs, i));
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.status = RunStatus::Reported
    })
    .unwrap();
    let runs = r.svc.runs();
    assert!(
        r.svc.land_eligible(&runs, i),
        "the same record, reported, is"
    );
}

async fn ends_with_no_round(state: PrState, how: &str) {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    set_pull(&r, 7, pull(state, CiVerdict::Green, Mergeable::Unknown));
    let t = now_ms();
    step(&r, t).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 1);
    assert_eq!(rec.status, RunStatus::Reported);
    assert_eq!(rec.landing.unwrap().ended.as_deref(), Some(how));
    // Never asked again.
    step(&r, t + 10 * LAND_CHECK_EVERY_MS).await;
    assert_eq!(asks(&r, 7), 1);
}

#[tokio::test]
async fn a_merged_pull_request_ends_the_landing_with_no_round() {
    ends_with_no_round(PrState::Merged, "merged at 2026-12-09T10:00:00Z as c0ffee").await;
}

#[tokio::test]
async fn a_closed_pull_request_ends_the_landing_with_no_round() {
    ends_with_no_round(PrState::Closed, "closed without merging").await;
}

// ---- STILL SWEPT ---------------------------------------------------------------------------------

#[tokio::test]
async fn a_run_closed_because_its_report_was_archived_is_still_swept() {
    let s = Scratch::new();
    let (r, id) = swept_after(&s, |x| {
        x.status = RunStatus::Closed;
        x.closed_reason = Some(CLOSED_REPORT_ARCHIVED.into());
        x.archived_at = Some(rfc(now_ms()));
        x.archived_reason = Some(ARCHIVED_REPORT_ARCHIVED.into());
    })
    .await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.round().unwrap().auto.as_deref(), Some(AUTO_LAND));
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(
        rec.archived_at, None,
        "a land round brings it back to the list"
    );
}

#[tokio::test]
async fn a_studio_run_that_merges_settled_reported_with_its_pull_request_open_is_swept() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    set_main(&r, M1);
    set_pull(&r, 31, open(CiVerdict::Red));
    let req = StartRequest {
        merge: Some(true),
        ..free_in("o/n", "studio-land")
    };
    let id = r.svc.start(req).await.unwrap().run_id;
    assert!(r.svc.get(&id).unwrap().merges);
    lock(&r.forge.heads_of).insert(url(31), r.svc.get(&id).unwrap().branch);
    finish_round(
        &r,
        &id,
        0,
        Some("CI is still red on https://github.com/o/n/pull/31 when I stopped.\n"),
        "",
    );
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 2, "{:?}", rec.rounds);
    let round = rec.round().unwrap();
    assert_eq!(round.auto.as_deref(), Some(AUTO_LAND));
    let text = round.text.as_deref().unwrap();
    assert!(text.starts_with("First run `git fetch origin`"), "{text}");
    assert!(
        text.contains(
            "`gh pr merge 31 --squash --delete-branch --admin --subject \"$title (#31)\" \
             --body \"$body\"`"
        ),
        "{text}"
    );
    assert!(matches!(rec.status, RunStatus::Queued | RunStatus::Running));
}

#[tokio::test]
async fn after_a_restart_a_record_from_before_the_sweep_is_picked_up_from_its_report() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let first = rig(&s);
    let req = StartRequest {
        merge: Some(true),
        ..free_in("o/n", "old-run")
    };
    let id = first.svc.start(req).await.unwrap().run_id;
    finish_round(
        &first,
        &id,
        0,
        Some("Opened https://github.com/o/n/pull/41 and CI is red.\n"),
        "",
    );
    // The bridge of the day: GitHub unanswered, and then the record as an older bridge left it.
    step(&first, now_ms()).await;
    update_run(&first.svc.settings.run_dir(&id), |x| x.landing = None).unwrap();
    assert_eq!(rounds(&first, &id), 1);
    // A new bridge process.
    let r = rig(&s);
    set_main(&r, M1);
    set_pull(&r, 41, open(CiVerdict::Red));
    lock(&r.forge.heads_of).insert(url(41), r.svc.get(&id).unwrap().branch);
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.round().unwrap().auto.as_deref(), Some(AUTO_LAND));
    assert_eq!(rec.landing.unwrap().url, "https://github.com/o/n/pull/41");
}

// ---- PURE PARTS ---------------------------------------------------------------------------------

#[test]
fn the_land_text_is_pinned() {
    assert_eq!(
        land_text(
            LandNeed::Fix(CiVerdict::Red),
            "https://github.com/o/n/pull/7",
            "main",
            false
        ),
        "First run `git fetch origin` and merge `origin/main` into this branch: never rebase, \
         never force push.\n\n\
         CI is red on the pull request's head: read the failing checks' logs and fix what they \
         report.\n\n\
         Fix any failure this change caused. A failing check in code this change did not touch \
         that passes on `main` is not yours to fix: name it in your report and re-trigger CI \
         with an empty commit (`git commit --allow-empty -m \"Re-trigger CI\"`). Never edit that \
         test, its weight or any time budget.\n\n\
         Push, and once every check is green on the head commit merge it yourself: `gh pr merge \
         7 --squash --delete-branch --admin --subject \"$title (#7)\" --body \"$body\"` (mark \
         it ready first with `gh pr ready 7` if it is a draft). The squash message is the pull request's own title and body, never its branch's commit \
         messages: GitHub's default squash message carries every commit message on the branch, \
         and a `[skip ci]` in one skips CI on `main`. Read them with `gh pr view 7 --json \
         title,body`, take out any CI skip marker (`[skip ci]`, `[ci skip]`, `[no ci]`, \
         `[skip actions]`, `[actions skip]`, `***NO_CI***`, in any case), and pass them to `gh \
         pr merge` as the shell variables `title` and `body`, never pasted into the command, \
         where a backtick or `$(` in the body would run. Then confirm `main` CI started \
         on the merge commit, and start any workflow that runs on a push to `main` and did not \
         with `gh workflow run <workflow> --ref main`. If CI is still red when you stop, say so \
         in your report.\n\n\
         This round only resolves conflicts with `main` and fixes failures the merge caused, \
         within about an hour. If it needs more, commit what is done, start a line of your \
         report with `needs a normal round` and say why, and stop: the bridge then gives the work \
         a normal round.\n\n\
         This is an automatic land round: the run merges its own pull request, \
         https://github.com/o/n/pull/7, and it is still open. The bridge rounds it again while \
         it stays open, at most 4 times in a row before it asks Jeremy.\n"
    );
    let cloud = land_text(
        LandNeed::Merge,
        "https://github.com/o/n/pull/7",
        "main",
        true,
    );
    assert!(cloud.contains(
        "It already rebases the branch onto a freshly fetched `origin/main` before it pushes: \
         keep that, and do not fight it."
    ));
    assert!(!cloud.contains("gh pr merge"));
    for text in [
        cloud,
        land_text(
            LandNeed::Resolve,
            "https://github.com/o/n/pull/7",
            "main",
            true,
        ),
        land_text(
            LandNeed::Fix(CiVerdict::None),
            "https://github.com/o/n/pull/7",
            "main",
            false,
        ),
    ] {
        assert!(text.contains("never rebase, never force push"));
        assert!(text.contains("Never edit that test, its weight or any time budget."));
    }
}

#[test]
fn a_land_round_on_another_base_checks_ci_on_that_base() {
    let text = land_text(
        LandNeed::Merge,
        "https://github.com/o/n/pull/9",
        "release",
        false,
    );
    assert!(
        text.contains("Then confirm `release` CI started on the merge commit"),
        "{text}"
    );
    assert!(text.contains("runs on a push to `release`"), "{text}");
    assert!(
        text.contains("`gh workflow run <workflow> --ref release`"),
        "{text}"
    );
    assert!(!text.contains("--ref main"), "{text}");
    assert!(!text.contains("`main` CI"), "{text}");
    // The squash message rule names this pull request, not a placeholder.
    assert!(text.contains("`gh pr view 9 --json title,body`"), "{text}");
    assert!(!text.contains("<n>"), "{text}");
}

#[test]
fn the_ci_verdict_reads_check_runs_and_commit_statuses() {
    use crate::hostrun::sys::{ci_verdict, parse_branch_head, parse_pull_landing};
    let run = |status: &str, conclusion: &str| serde_json::json!({"__typename": "CheckRun", "status": status, "conclusion": conclusion});
    let ctx = |state: &str| serde_json::json!({"__typename": "StatusContext", "state": state});
    assert_eq!(ci_verdict(&serde_json::json!([])), CiVerdict::None);
    assert_eq!(ci_verdict(&Value::Null), CiVerdict::None);
    assert_eq!(
        ci_verdict(&serde_json::json!([
            run("COMPLETED", "SUCCESS"),
            run("COMPLETED", "SKIPPED"),
            ctx("SUCCESS")
        ])),
        CiVerdict::Green
    );
    assert_eq!(
        ci_verdict(&serde_json::json!([
            run("COMPLETED", "SUCCESS"),
            run("IN_PROGRESS", "")
        ])),
        CiVerdict::Pending
    );
    assert_eq!(
        ci_verdict(&serde_json::json!([
            run("IN_PROGRESS", ""),
            run("COMPLETED", "FAILURE")
        ])),
        CiVerdict::Red
    );
    assert_eq!(
        ci_verdict(&serde_json::json!([ctx("PENDING")])),
        CiVerdict::Pending
    );
    assert_eq!(
        ci_verdict(&serde_json::json!([ctx("ERROR")])),
        CiVerdict::Red
    );
    assert_eq!(
        ci_verdict(&serde_json::json!([run("COMPLETED", "TIMED_OUT")])),
        CiVerdict::Red
    );

    let v = serde_json::json!({
        "state": "OPEN",
        "isDraft": true,
        "mergeable": "CONFLICTING",
        "headRefOid": "abc",
        "baseRefName": "main",
        "statusCheckRollup": [run("COMPLETED", "FAILURE")],
        "mergedAt": null,
        "mergeCommit": null,
    });
    let p = parse_pull_landing(&v).unwrap();
    assert_eq!(p.state, PrState::Open);
    assert!(p.draft);
    assert_eq!(p.mergeable, Mergeable::Conflicting);
    assert_eq!(p.head_sha.as_deref(), Some("abc"));
    assert_eq!(p.base, "main");
    assert_eq!(p.ci, CiVerdict::Red);
    let merged = serde_json::json!({
        "state": "MERGED",
        "isDraft": false,
        "mergeable": "UNKNOWN",
        "headRefOid": "abc",
        "baseRefName": "main",
        "statusCheckRollup": [],
        "mergedAt": "2026-12-09T10:00:00Z",
        "mergeCommit": {"oid": "c0ffee"},
    });
    let p = parse_pull_landing(&merged).unwrap();
    assert_eq!(p.state, PrState::Merged);
    assert_eq!(p.merge_commit.as_deref(), Some("c0ffee"));
    assert_eq!(p.mergeable, Mergeable::Unknown);
    assert!(parse_pull_landing(&serde_json::json!({"state": "OPEN"})).is_err());

    assert_eq!(
        parse_branch_head(&serde_json::json!({"object": {"sha": M1}})).unwrap(),
        M1
    );
    assert!(parse_branch_head(&serde_json::json!({})).is_err());
}

#[test]
fn the_run_pull_request_is_the_last_one_of_its_own_repository() {
    let report = "Depends on https://github.com/o/other/pull/3, then opened \
                  https://github.com/o/n/pull/9.";
    assert_eq!(
        run_pull_url(report, "o/n").as_deref(),
        Some("https://github.com/o/n/pull/9")
    );
    assert_eq!(run_pull_url("nothing here", "o/n"), None);
    // Of its own repository's, the last: a related one cited first is not the run's.
    assert_eq!(
        run_pull_url(
            "Follow-up to https://github.com/o/n/pull/5. Opened https://github.com/o/n/pull/9.",
            "o/n"
        )
        .as_deref(),
        Some("https://github.com/o/n/pull/9")
    );
    assert_eq!(run_pull_url(report, "o/none"), None);
}

#[test]
fn a_record_without_landing_reads_and_writes_as_before() {
    let rec = RunRecord {
        run_id: "X1".into(),
        ..RunRecord::default()
    };
    let v = serde_json::to_value(&rec).unwrap();
    assert!(v.get("landing").is_none());
    let back: RunRecord = serde_json::from_value(v).unwrap();
    assert_eq!(back.landing, None);
}

#[test]
fn land_step_rounds_a_green_pull_request_whose_mergeability_never_settles() {
    use crate::hostrun::land::{land_step, LandStep};
    let unknown = pull(PrState::Open, CiVerdict::Green, Mergeable::Unknown);
    let fresh = Landing::default();
    let now = 1_800_000_000_000;
    assert_eq!(
        land_step(&unknown, &fresh, 0, None, Some(M1), None, now),
        LandStep::Wait("green".into())
    );
    let seen = Landing {
        verdict: Some("green".into()),
        head_sha: Some(HEAD.into()),
        ..Landing::default()
    };
    assert_eq!(
        land_step(&unknown, &seen, 0, None, Some(M1), None, now),
        LandStep::Land(LandNeed::Merge)
    );
    // A new head is asked again first.
    let moved = Landing {
        head_sha: Some(M2.into()),
        ..seen
    };
    assert_eq!(
        land_step(&unknown, &moved, 0, None, Some(M1), None, now),
        LandStep::Wait("green".into())
    );
}

#[test]
fn land_step_waits_on_red_from_the_same_main_but_not_once_the_cap_is_reached() {
    use crate::hostrun::land::{land_step, LandStep};
    let red = open(CiVerdict::Red);
    let l = Landing {
        base_sha: Some(M1.into()),
        ..Landing::default()
    };
    let now = 1_800_000_000_000;
    let just = Some(now - 1000);
    assert_eq!(
        land_step(&red, &l, 1, just, Some(M1), None, now),
        LandStep::Wait("red".into())
    );
    // `main` moved, or the base could not be read (counts as unmoved), or the wait passed.
    assert_eq!(
        land_step(&red, &l, 1, just, Some(M2), None, now),
        LandStep::Land(LandNeed::Fix(CiVerdict::Red))
    );
    assert_eq!(
        land_step(&red, &l, 1, just, None, None, now),
        LandStep::Wait("red".into())
    );
    assert_eq!(
        land_step(
            &red,
            &l,
            1,
            Some(now - LAND_RED_WAIT_MS),
            Some(M1),
            None,
            now
        ),
        LandStep::Land(LandNeed::Fix(CiVerdict::Red))
    );
    // No land round yet: at once. At the cap: at once too, so the caller sends it to Jeremy.
    assert_eq!(
        land_step(&red, &l, 0, None, Some(M1), None, now),
        LandStep::Land(LandNeed::Fix(CiVerdict::Red))
    );
    assert_eq!(
        land_step(&red, &l, LAND_ROUND_CAP, just, Some(M1), None, now),
        LandStep::Land(LandNeed::Fix(CiVerdict::Red))
    );
    // Pending on one head for the red wait counts as red; a new head starts over.
    let pending = open(CiVerdict::Pending);
    let stuck = Landing {
        head_sha: Some(HEAD.into()),
        pending_since: Some(rfc(now - LAND_RED_WAIT_MS)),
        ..Landing::default()
    };
    assert_eq!(
        land_step(&pending, &stuck, 0, None, Some(M1), None, now),
        LandStep::Land(LandNeed::Fix(CiVerdict::Pending))
    );
    let newer = Landing {
        head_sha: Some(M2.into()),
        ..stuck
    };
    assert_eq!(
        land_step(&pending, &newer, 0, None, Some(M1), None, now),
        LandStep::Wait("pending".into())
    );
}

#[tokio::test]
async fn a_pull_request_whose_head_is_not_the_runs_branch_is_never_landed() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    // The report named a related pull request of the same repository, not the run's own.
    lock(&r.forge.heads_of).insert(url(7), "jesse/someone-else".into());
    let t = now_ms();
    step(&r, t).await;
    step(&r, t + 10 * LAND_CHECK_EVERY_MS).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 1);
    assert_eq!(rec.status, RunStatus::Reported);
    let ended = rec.landing.unwrap().ended.unwrap();
    assert!(
        ended.starts_with("not the run's own pull request"),
        "{ended}"
    );
    assert_eq!(asks(&r, 7), 1, "read once, then left alone");
}

#[tokio::test]
async fn a_land_round_carried_on_by_a_restart_still_holds_its_repository_slot() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig_wide(&s);
    set_main(&r, M1);
    let mut ids = Vec::new();
    for n in 11..=14 {
        set_pull(&r, n, open(CiVerdict::Red));
        let id = cloud_run(&r, &s, "o/n", &format!("carry-{n}"), true, None);
        end_job(&r, &id, n);
        ids.push(id);
    }
    let t = now_ms();
    step(&r, t).await;
    assert_eq!(rounds(&r, &ids[3]), 1, "three at once");
    // The first land round was cut off and carried on by its restart round: still landing.
    update_run(&r.svc.settings.run_dir(&ids[0]), |x| {
        let n = x.rounds.len() as u32 + 1;
        x.rounds.push(Round {
            n,
            text: Some(CONTINUE_TEXT.into()),
            queued_at: rfc(now_ms()),
            auto: Some(AUTO_RESTART.into()),
            ..Round::default()
        });
        x.status = RunStatus::Queued;
    })
    .unwrap();
    step(&r, t + LAND_CHECK_EVERY_MS).await;
    step(&r, t + 2 * LAND_CHECK_EVERY_MS).await;
    assert_eq!(rounds(&r, &ids[3]), 1, "the carried round still counts");
}

#[tokio::test]
async fn a_studio_run_on_a_repository_put_on_the_deny_list_later_is_never_swept() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    set_main(&r, M1);
    set_pull(&r, 51, open(CiVerdict::Red));
    let req = StartRequest {
        merge: Some(true),
        ..free_in("o/n", "denied-later")
    };
    let id = r.svc.start(req).await.unwrap().run_id;
    assert!(
        r.svc.get(&id).unwrap().merges,
        "decided before the deny list changed"
    );
    lock(&r.forge.heads_of).insert(url(51), r.svc.get(&id).unwrap().branch);
    r.svc.set_merge_deny(vec!["o/*".into()]);
    finish_round(
        &r,
        &id,
        0,
        Some("Opened https://github.com/o/n/pull/51 and CI is red.\n"),
        "",
    );
    let t = now_ms();
    step(&r, t).await;
    step(&r, t + LAND_CHECK_EVERY_MS).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 1);
    assert!(rec.landing.is_none());
    assert_eq!(asks(&r, 51), 0);
}

#[tokio::test]
async fn after_a_restart_an_old_record_archived_for_its_age_is_still_picked_up() {
    let s = Scratch::new();
    let (first, id) = red_cloud_run(&s, None).await;
    update_run(&first.svc.settings.run_dir(&id), |x| {
        x.landing = None;
        x.finished_at = Some(rfc(now_ms() - 15 * DAY_MS));
    })
    .unwrap();
    std::fs::write(
        s.notes().join(last_round(&first, &id).report_path.unwrap()),
        "Opened https://github.com/o/n/pull/7 and CI is red.\n",
    )
    .unwrap();
    // A new bridge process: its pass archives the record for its age, and the sweep still lands
    // its open pull request, bringing it back to the list.
    let r = rig_wide(&s);
    set_main(&r, M1);
    set_pull(&r, 7, open(CiVerdict::Red));
    lock(&r.forge.heads_of).insert(url(7), "jesse/red".into());
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.round().unwrap().auto.as_deref(), Some(AUTO_LAND));
    assert_eq!(rec.archived_at, None);
}

#[tokio::test]
async fn a_pull_request_from_a_fork_with_the_runs_branch_name_is_never_landed() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    let mut p = open(CiVerdict::Green);
    p.cross_repository = true;
    set_pull(&r, 7, p);
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.rounds.len(), 1);
    let ended = rec.landing.unwrap().ended.unwrap();
    assert!(ended.contains("in another repository"), "{ended}");
}

#[tokio::test]
async fn a_land_round_that_cannot_be_prepared_four_checks_in_a_row_needs_jeremy() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    // The run's branch is gone from origin: nothing to continue from.
    sh(
        &s.base.join("remote/o/n.git"),
        &["update-ref", "-d", "refs/heads/jesse/red"],
    );
    let t = now_ms();
    for k in 0..LAND_ROUND_CAP as u64 - 1 {
        step(&r, t + k * LAND_CHECK_EVERY_MS).await;
        let rec = r.svc.get(&id).unwrap();
        assert_eq!(rec.status, RunStatus::Reported, "check {k}");
        assert_eq!(rec.landing.unwrap().prepare_failures, k as u32 + 1);
    }
    assert!(pushes(&r).is_empty());
    step(&r, t + 3 * LAND_CHECK_EVERY_MS).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.rounds.len(), 1);
    let line = rec.landing.unwrap().stopped.unwrap();
    assert!(
        line.starts_with("NEEDS YOU: https://github.com/o/n/pull/7"),
        "{line}"
    );
    assert!(line.contains("could not be prepared"), "{line}");
    assert_eq!(pushes(&r).len(), 1);
    step(&r, t + 10 * LAND_CHECK_EVERY_MS).await;
    assert_eq!(pushes(&r).len(), 2);
    assert_eq!(pushes(&r)[0].0, "Run stuck");
    assert_eq!(pushes(&r)[1].0, "Stuck runs");
    assert_eq!(pushes(&r)[1].1, pushes(&r)[0].1.replace("just now", "1h"));
}

/// A merging cloud run past [`LAND_ROUND_CAP`] land rounds, conflicting, its report archived:
/// the next check is the cap's.
async fn at_the_cap(s: &Scratch) -> (Rig, String, u64) {
    let (r, id) = red_cloud_run(s, None).await;
    set_pull(
        &r,
        7,
        pull(PrState::Open, CiVerdict::Red, Mergeable::Conflicting),
    );
    let mut t = now_ms();
    for _ in 0..LAND_ROUND_CAP {
        step(&r, t).await;
        run_round(&r, s, &id, 7);
        t += LAND_CHECK_EVERY_MS;
    }
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.status = RunStatus::Closed;
        x.closed_reason = Some(CLOSED_REPORT_ARCHIVED.into());
        x.closed_at = Some(rfc(now_ms()));
        x.archived_at = Some(rfc(now_ms()));
        x.archived_reason = Some(ARCHIVED_REPORT_ARCHIVED.into());
    })
    .unwrap();
    (r, id, t)
}

#[tokio::test]
async fn the_cap_on_an_archived_run_reopens_it_as_a_question() {
    let s = Scratch::new();
    let (r, id, t) = at_the_cap(&s).await;
    step(&r, t).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.archived_at, None);
    assert_eq!(rec.archived_reason, None);
    assert_eq!(rec.closed_reason, None);
    assert_eq!(rec.closed_at, None);
    // In the runs list, not among the archived.
    let list = r.svc.list_json();
    assert!(list["runs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["run_id"] == id.as_str()));
}

#[tokio::test]
async fn the_cap_sends_its_push_only_once_the_record_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new();
    let (r, id, t) = at_the_cap(&s).await;
    let dir = r.svc.settings.run_dir(&id);
    let before = pushes(&r).len();
    // The record cannot be written: no push, and the run is as it was.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    step(&r, t).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(pushes(&r).len(), before);
    assert_eq!(r.svc.get(&id).unwrap().status, RunStatus::Closed);
    // Writable again: the next check sends it to Jeremy, with one push.
    step(&r, t + LAND_CHECK_EVERY_MS).await;
    assert_eq!(r.svc.get(&id).unwrap().status, RunStatus::NeedsYou);
    assert_eq!(pushes(&r).len(), before + 1);
}

#[tokio::test]
async fn no_next_check_is_served_while_a_land_round_is_queued_or_after_a_close() {
    let s = Scratch::new();
    let (r, id) = red_cloud_run(&s, None).await;
    assert!(run_json(&r.svc.get(&id).unwrap())["landing"]["next_check_at"].is_string());
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert!(run_json(&rec)["landing"]["next_check_at"].is_null());
    run_round(&r, &s, &id, 7);
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.status = RunStatus::Closed;
        x.closed_reason = Some(CLOSED_BY_JEREMY.into());
    })
    .unwrap();
    assert!(run_json(&r.svc.get(&id).unwrap())["landing"]["next_check_at"].is_null());
}

#[test]
fn a_forge_command_past_its_limit_is_stopped() {
    let mut cmd = std::process::Command::new("sleep");
    cmd.arg("0.5");
    let started = std::time::Instant::now();
    let got = crate::hostrun::sys::output_within(cmd, std::time::Duration::from_millis(50));
    assert!(got.unwrap_err().contains("was stopped"));
    assert!(started.elapsed() < std::time::Duration::from_millis(400));
    let mut ok = std::process::Command::new("echo");
    ok.arg("hi");
    let out = crate::hostrun::sys::output_within(ok, std::time::Duration::from_secs(5)).unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hi\n");
}

mod attention;
mod known_red;
mod main_red;

// ---- DJ76: A LAND ROUND ONLY LANDS -------------------------------------------------------------

use crate::hostrun::land::{
    asks_normal_round, handoff_round_live, land_round_live_kind, land_text_within, AUTO_HANDOFF,
    DEFAULT_LAND_ROUND_AGENT_MINUTES,
};

fn auto_round(n: u32, auto: Option<&str>) -> Round {
    Round {
        n,
        auto: auto.map(str::to_string),
        ..Round::default()
    }
}

#[test]
fn the_cap_of_four_counts_only_land_rounds_and_a_handoff_neither_counts_nor_resets_it() {
    let rec = |autos: &[Option<&str>]| RunRecord {
        rounds: autos
            .iter()
            .enumerate()
            .map(|(i, a)| auto_round(i as u32 + 1, *a))
            .collect(),
        ..RunRecord::default()
    };
    let land = Some(AUTO_LAND);
    let handoff = Some(AUTO_HANDOFF);
    // Three land rounds, each handing off to a normal round: three, not six, and not reset.
    let r = rec(&[None, land, handoff, land, handoff, land, handoff]);
    assert_eq!(land_rounds_used(&r), 3);
    assert!(handoff_round_live(&r));
    assert!(
        !land_round_live_kind(&r),
        "a handoff round is not a land round"
    );
    // The fourth land round reaches the cap.
    let r = rec(&[None, land, handoff, land, handoff, land, handoff, land]);
    assert_eq!(land_rounds_used(&r), LAND_ROUND_CAP);
    assert!(land_round_live_kind(&r));
    assert!(!handoff_round_live(&r));
    // Jeremy's reply still ends the count.
    let r = rec(&[None, land, handoff, None, land]);
    assert_eq!(land_rounds_used(&r), 1);
    // A continuation of a handoff round is still the handoff round.
    let r = rec(&[None, land, handoff, Some(AUTO_CONTINUATION)]);
    assert!(handoff_round_live(&r));
    assert_eq!(land_rounds_used(&r), 1);
}

#[test]
fn a_land_round_s_prompt_says_it_only_lands_within_its_budget() {
    let text = land_text_within(
        LandNeed::Resolve,
        "https://github.com/o/n/pull/7",
        "main",
        true,
        DEFAULT_LAND_ROUND_AGENT_MINUTES,
    );
    assert!(
        text.contains(
            "This round only resolves conflicts with `main` and fixes failures the merge caused, \
             within about an hour. If it needs more, commit what is done, start a line of your \
             report with `needs a normal round` and say why, and stop"
        ),
        "{text}"
    );
    let text = land_text_within(
        LandNeed::Merge,
        "https://github.com/o/n/pull/7",
        "main",
        false,
        90,
    );
    assert!(text.contains("within about 90 minutes"), "{text}");
    // A line that starts with the phrase, past list marks, quotes, emphasis or backticks.
    assert!(asks_normal_round(
        "Done in part.\n\nNeeds a normal round: the rename touches 40 files."
    ));
    assert!(asks_normal_round(
        "Done in part.\n- `needs a normal round`: the rename."
    ));
    assert!(asks_normal_round(
        "> **NEEDS A NORMAL ROUND** for the schema change."
    ));
    // The phrase inside a sentence, quoted or denied, is not the agent asking.
    assert!(!asks_normal_round(
        "Merged successfully. The earlier assessment that this needs a normal round was wrong."
    ));
    assert!(!asks_normal_round(
        "It does not need a normal round: merged."
    ));
    assert!(!asks_normal_round("Merged."));
}

#[test]
fn a_land_round_s_budget_defaults_to_an_hour_and_zero_is_refused() {
    assert_eq!(DEFAULT_LAND_ROUND_AGENT_MINUTES, 60);
    let d = crate::devjob::DevJobSettings::default();
    assert_eq!(d.land_round_agent_minutes, 60);
    let t: crate::devjob::DevJobToml = toml::from_str("land_round_agent_minutes = 45").unwrap();
    let set = crate::devjob::DevJobSettings::from_toml(Some(t), "/h");
    assert_eq!(set.land_round_agent_minutes, 45);
    assert!(set.problems(false).is_empty(), "{:?}", set.problems(false));
    let t: crate::devjob::DevJobToml = toml::from_str("land_round_agent_minutes = 0").unwrap();
    let zero = crate::devjob::DevJobSettings::from_toml(Some(t), "/h");
    assert!(zero
        .problems(false)
        .iter()
        .any(|p| p.contains("land_round_agent_minutes")));
}

/// A Studio land round past its budget is stopped by the watcher, and its end queues a normal
/// round with one push that says why.
#[tokio::test]
async fn a_studio_land_round_past_its_budget_is_stopped_and_hands_off_to_a_normal_round() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    set_main(&r, M1);
    set_pull(&r, 32, open(CiVerdict::Red));
    let req = StartRequest {
        merge: Some(true),
        ..free_in("o/n", "studio-big")
    };
    let id = r.svc.start(req).await.unwrap().run_id;
    lock(&r.forge.heads_of).insert(url(32), r.svc.get(&id).unwrap().branch);
    finish_round(
        &r,
        &id,
        0,
        Some("CI is still red on https://github.com/o/n/pull/32 when I stopped.\n"),
        "",
    );
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.round().unwrap().auto.as_deref(), Some(AUTO_LAND));
    if rec.status == RunStatus::Queued {
        step(&r, now_ms()).await;
    }
    assert_eq!(r.svc.get(&id).unwrap().status, RunStatus::Running);
    agent_spawned(&r, &id);
    // 59 minutes in: nothing.
    let started = now_ms() - 59 * 60_000;
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.round_mut().unwrap().started_at = Some(rfc(started));
    })
    .unwrap();
    r.svc.scan(now_ms());
    assert_eq!(last_round(&r, &id).budget_stopped_at, None);
    // 61 minutes in: stopped.
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.round_mut().unwrap().started_at = Some(rfc(now_ms() - 61 * 60_000));
    })
    .unwrap();
    r.svc.scan(now_ms());
    let stopped = last_round(&r, &id);
    assert!(stopped.budget_stopped_at.is_some(), "{stopped:?}");
    assert_eq!(stopped.cancel_requested_at, None, "not a cancel");
    // The agent goes on SIGTERM.
    let dir = r.svc.settings.run_dir(&id);
    write_exit(
        &dir,
        &ExitInfo {
            round: stopped.n,
            code: None,
            signal: Some(libc::SIGTERM),
            ended_at: rfc(now_ms()),
        },
    )
    .unwrap();
    r.launcher.gone(&id);
    let before = pushes(&r).len();
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    let why = crate::hostrun::land::over_budget_reason(60);
    assert_eq!(rec.rounds.len(), 3, "{:?}", rec.rounds);
    assert_eq!(rec.rounds[1].handed_off.as_deref(), Some(why.as_str()));
    assert_eq!(rec.rounds[1].outcome, Some(RunStatus::Failed));
    assert_eq!(rec.round().unwrap().auto.as_deref(), Some(AUTO_HANDOFF));
    assert!(matches!(rec.status, RunStatus::Queued | RunStatus::Running));
    assert_eq!(land_rounds_used(&rec), 1);
    // The report leads with the line, and the push says it.
    let report = std::fs::read_to_string(
        s.notes()
            .join(rec.rounds[1].report_path.as_deref().unwrap()),
    )
    .unwrap();
    assert!(
        report.contains(&crate::hostrun::land::handoff_line(&why)),
        "{report}"
    );
    let new: Vec<_> = pushes(&r).into_iter().skip(before).collect();
    assert!(
        new.iter()
            .any(|(t, b, _)| t.contains("handed off")
                && *b == crate::hostrun::land::handoff_line(&why)),
        "{new:?}"
    );
    assert!(
        !new.iter().any(|(t, _, _)| t.contains("failed")),
        "no failure push for a round that handed off: {new:?}"
    );
}

/// The land sweep stamps the configured budget on the land round it queues, and the round's
/// text says that budget.
#[tokio::test]
async fn the_land_sweep_stamps_the_configured_budget_on_its_round() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig_wide(&s);
    r.svc.set_land_round_agent_minutes(45);
    set_main(&r, M1);
    set_pull(&r, 7, open(CiVerdict::Red));
    let id = cloud_run(&r, &s, "o/n", "stamp", true, None);
    end_job(&r, &id, 7);
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    let round = rec.round().unwrap();
    assert_eq!(round.auto.as_deref(), Some(AUTO_LAND));
    assert_eq!(round.agent_budget_minutes, Some(45));
    assert_eq!(crate::hostrun::land::land_budget(&rec), Some(45));
    assert!(
        round
            .text
            .as_deref()
            .unwrap()
            .contains("within about 45 minutes"),
        "{:?}",
        round.text
    );
    // A later change of the key does not touch the round already queued.
    r.svc.set_land_round_agent_minutes(60);
    assert_eq!(
        crate::hostrun::land::land_budget(&r.svc.get(&id).unwrap()),
        Some(45)
    );
}

/// A Studio land round queued before land rounds had a budget (no stamp) runs on: a deploy
/// never stops a round that was already queued or running.
#[tokio::test]
async fn a_studio_land_round_queued_before_the_budget_is_never_stopped() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    set_main(&r, M1);
    set_pull(&r, 33, open(CiVerdict::Red));
    let req = StartRequest {
        merge: Some(true),
        ..free_in("o/n", "studio-old")
    };
    let id = r.svc.start(req).await.unwrap().run_id;
    lock(&r.forge.heads_of).insert(url(33), r.svc.get(&id).unwrap().branch);
    finish_round(
        &r,
        &id,
        0,
        Some("CI is still red on https://github.com/o/n/pull/33 when I stopped.\n"),
        "",
    );
    step(&r, now_ms()).await;
    if r.svc.get(&id).unwrap().status == RunStatus::Queued {
        step(&r, now_ms()).await;
    }
    assert_eq!(r.svc.get(&id).unwrap().status, RunStatus::Running);
    agent_spawned(&r, &id);
    // As an older bridge queued it: a land round with no budget, running for two hours.
    update_run(&r.svc.settings.run_dir(&id), |x| {
        let cur = x.round_mut().unwrap();
        cur.agent_budget_minutes = None;
        cur.started_at = Some(rfc(now_ms() - 120 * 60_000));
    })
    .unwrap();
    r.svc.scan(now_ms());
    let round = last_round(&r, &id);
    assert_eq!(round.budget_stopped_at, None, "{round:?}");
    assert_eq!(r.svc.get(&id).unwrap().status, RunStatus::Running);
    // And its end hands nothing off, even when its report has the phrase.
    finish_round(&r, &id, 0, Some("Needs a normal round: the rename.\n"), "");
    step(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    assert!(
        rec.rounds.iter().all(|x| x.handed_off.is_none()),
        "{:?}",
        rec.rounds
    );
    assert!(rec
        .rounds
        .iter()
        .all(|x| x.auto.as_deref() != Some(AUTO_HANDOFF)));
}

#[test]
fn a_handed_off_report_line_reads_back_with_its_checkpoint() {
    let why = crate::hostrun::land::over_budget_reason(60);
    let line = format!(
        "{} Its work is saved on jesse/x-wip at c0ffee1.",
        crate::hostrun::land::handoff_line(&why)
    );
    let report = format!("---\nrun: X\n---\n{line}\n\nthe agent's words\n");
    assert_eq!(
        crate::hostrun::land::reported_handoff(&report),
        Some((why.clone(), Some("c0ffee1".to_string())))
    );
    let asked = crate::hostrun::land::handoff_line(crate::hostrun::land::ASKED_REASON);
    assert_eq!(
        crate::hostrun::land::reported_handoff(&format!("{asked}\n\nwords")),
        Some((crate::hostrun::land::ASKED_REASON.to_string(), None))
    );
    // The agent's own words quoting the prefix mid-line are not the bridge's line.
    assert_eq!(
        crate::hostrun::land::reported_handoff("I was told HANDED OFF: x; no."),
        None
    );
    // The normal round names a checkpoint only when one was checked.
    let with = crate::hostrun::land::handoff_text(&why, "main", Some(("jesse/x-wip", "c0ffee1")));
    assert!(with.contains("`jesse/x-wip` at commit c0ffee1"), "{with}");
    let without = crate::hostrun::land::handoff_text(&why, "main", None);
    assert!(!without.contains("-wip"), "{without}");
}

#[test]
fn a_handoff_round_waits_by_its_priority_while_a_land_round_still_goes_first() {
    let rec = |id: &str, prio: Priority, auto: Option<&str>| RunRecord {
        run_id: id.into(),
        priority: prio,
        queued_at: Some("2026-12-20T10:00:00Z".into()),
        rounds: vec![auto_round(1, None), auto_round(2, auto)],
        ..RunRecord::default()
    };
    let high = rec("A-high", Priority::High, None);
    let handoff = rec("B-handoff", Priority::Low, Some(AUTO_HANDOFF));
    let land = rec("C-land", Priority::Low, Some(AUTO_LAND));
    assert_eq!(queue_order(&high, &handoff), std::cmp::Ordering::Less);
    assert_eq!(queue_order(&handoff, &high), std::cmp::Ordering::Greater);
    assert_eq!(queue_order(&land, &high), std::cmp::Ordering::Less);
}
