//! One run pipeline, Part B: a cloud run is reviewed as a Studio run is. The same reviewers
//! resolved by the same rule, the same review of the work (for a cloud run its pushed branch,
//! read from a scratch checkout), the same hand off text, and the answer as the chain's next
//! Job on the same branch and pull request, which alone may merge. The Job side is the real Job
//! builder; what the Job does on kc1 is a push to a local origin.

use super::review::{findings, settle, FakeReviewer, TWO_FINDINGS};
use super::*;
use crate::devjob::cloud::{self as dc, MergeDecision};
use crate::hostrun::review::{
    handoff_reply, ReviewStatus, HANDOFF_FINISH_CLOUD, HANDOFF_FINISH_NO_MERGE, REVIEWER_PROMPT,
};
use std::collections::BTreeMap;

fn rig_reviewing(s: &Scratch, defaults: &[&str], reviewer: Arc<FakeReviewer>) -> Rig {
    let mut st = settings(s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    st.default_reviewers = defaults.iter().map(|d| d.to_string()).collect();
    let r = rig_with(s, st);
    r.svc.attach_reviewer(reviewer);
    r
}

/// A cloud start that asks to merge at green.
fn merging() -> Option<CloudPart> {
    Some(CloudPart {
        merge: Some(true),
        ..CloudPart::default()
    })
}

fn free_reviewed(slug: &str, reviewer: &str) -> StartRequest {
    StartRequest {
        reviewer: Some(reviewer.into()),
        ..free_in("o/n", slug)
    }
}

/// The Job a run record executes as now, built by the cloud's own builder: its env and its
/// annotations.
fn job_of(
    r: &Rig,
    s: &Scratch,
    rec: &RunRecord,
) -> (dc::CloudRun, BTreeMap<String, String>, Value) {
    let section = r.svc.section_of(&rec.run_id).unwrap();
    let merge = dc::merge_decision(&rec.repo, dc::asked_merge(&s.notes(), rec), &[]);
    let run = dc::record_job(
        rec,
        &section,
        merge,
        crate::devjob::Agent::Claude,
        120,
        None,
        &r.svc.workflow_repos(),
    )
    .unwrap();
    let extras = crate::devjob::CloudJobExtras {
        run_id: run.run_id.clone(),
        merge: run.merge.clone(),
        merge_deny: String::new(),
        resources: dc::CloudSettings::default().job_resources(),
        services: false,
        agent_idle_minutes: crate::devjob::cloud::DEFAULT_AGENT_IDLE_MINUTES,
        chain: run.chain.clone(),
        review: run.review,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: crate::devjob::cloud::DEFAULT_CLOUD_MODEL.into(),
    };
    let job =
        crate::devjob::build_cloud_job("jesse-dev", "job", "cm", "img", &run.spec, &extras, "turn");
    let job = serde_json::to_value(job).unwrap();
    let env = job["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                e["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let ann = job["metadata"]["annotations"].clone();
    (run, env, ann)
}

/// What the Job does on kc1, here: a commit on `branch` pushed to the local origin `o/n`, and,
/// with `pull`, the pull request's head ref as GitHub keeps it. Returns the commit.
pub(super) fn push_work(
    s: &Scratch,
    branch: &str,
    file: &str,
    text: &str,
    message: &str,
    pull: Option<u64>,
) -> String {
    let remote = s.base.join("remote/o/n.git");
    let c = s.base.join(format!("pod-{}", branch.replace('/', "-")));
    if !c.exists() {
        sh(
            &s.base,
            &[
                "clone",
                "-q",
                &remote.to_string_lossy(),
                &c.to_string_lossy(),
            ],
        );
        sh(&c, &["checkout", "-q", "-b", branch]);
    }
    std::fs::create_dir_all(c.join(Path::new(file).parent().unwrap())).unwrap();
    std::fs::write(c.join(file), text).unwrap();
    sh(&c, &["add", "-A"]);
    sh(&c, &["commit", "-q", "-m", message]);
    sh(
        &c,
        &[
            "push",
            "-q",
            "-f",
            "origin",
            &format!("HEAD:refs/heads/{branch}"),
        ],
    );
    if let Some(n) = pull {
        sh(
            &c,
            &[
                "push",
                "-q",
                "-f",
                "origin",
                &format!("HEAD:refs/pull/{n}/head"),
            ],
        );
    }
    sh(&c, &["rev-parse", "HEAD"]).trim().to_string()
}

pub(super) fn ended(job: &str, status: RunStatus, report: &str) -> CloudEnd {
    CloudEnd {
        job: job.into(),
        status,
        report_path: Some(report.into()),
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    }
}

fn started(r: &Rig) -> usize {
    lock(&r.launcher.bootstrapped).len()
}

// ---- THE REVIEWED CLOUD RUN, START TO MERGE ---------------------------------------------------

#[tokio::test]
async fn a_reviewed_cloud_run_is_not_merged_before_its_review_is_answered_then_is() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]);
    let r = rig_reviewing(&s, &[], reviewer.clone());
    let req = StartRequest {
        review_focus: Some("the loop bounds".into()),
        ..free_reviewed("calc", "codex-write")
    };
    let id = r.svc.create_on(&req, merging()).unwrap().run_id;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.reviewer_ids(), ["codex-write"]);
    assert_eq!(rec.review_focus.as_deref(), Some("the loop bounds"));

    // 1. Its first Job: the run asks to merge, and its Job holds the merge for the review.
    let rec = r.svc.take_for_cloud(&s.notes()).unwrap();
    let (run, env, ann) = job_of(&r, &s, &rec);
    assert_eq!(run.run_id, id);
    assert_eq!(run.merge, MergeDecision::AtGreen);
    assert_eq!(env["REVIEW"], "hold");
    assert_eq!(ann[dc::ANN_REVIEW], "hold");
    // Not even an entrypoint that ignores `REVIEW` merges it; the decision rides on for later.
    assert_eq!(env["AUTO_MERGE"], "");
    assert_eq!(
        ann[dc::ANN_MERGE],
        MergeDecision::AtGreen.annotation().as_str()
    );
    assert!(
        run.spec.prompt.contains(HELD_WILL_MERGE),
        "{}",
        run.spec.prompt
    );
    r.svc.note_job(&id, "job-1", "jesse/calc").unwrap();
    let base = sh(&s.base.join("remote/o/n.git"), &["rev-parse", "main"])
        .trim()
        .to_string();
    let head = push_work(
        &s,
        "jesse/calc",
        "src/calc.rs",
        "fn sum() {}\n",
        "Add the sum",
        Some(1),
    );

    // 2. It ends with its draft pull request: the run is reviewed, not reported, nothing sent.
    let rec = r
        .svc
        .cloud_ended(&ended(
            "job-1",
            RunStatus::Reported,
            "Inbox/x-run-s-calc.md",
        ))
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing);
    assert_eq!(rec.rounds[0].outcome, Some(RunStatus::Reported));
    assert!(rec.rounds[0].notified);
    settle(&r).await;

    // 3. The review read the pushed branch, from a scratch checkout the bridge removed.
    let dir = r.svc.settings.run_dir(&id);
    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].cwd, dir.join("review-1"));
    assert!(calls[0].prompt.starts_with(REVIEWER_PROMPT));
    assert!(calls[0].prompt.contains("Write a file."));
    assert!(calls[0]
        .prompt
        .contains(&format!("## The diff, {base}..{head}")));
    assert!(calls[0].prompt.contains("+fn sum() {}"));
    assert!(!dir.join(REVIEW_RANGE_DIR).exists());
    assert!(!dir.join("review-1").exists());

    // 4. The hand off: the same text a Studio run is handed, queued as the run's next round,
    // for the cloud: no Studio slot starts it.
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    assert_eq!(rec.status, RunStatus::Queued);
    assert!(rec.on_cloud());
    assert_eq!(rec.waiting_for.as_deref(), Some(WAITING_CLOUD));
    let text = handoff_reply(&findings(), Some(HANDOFF_FINISH_CLOUD));
    assert_eq!(
        rec.round().unwrap().auto.as_deref(),
        Some(crate::hostrun::review::AUTO_REVIEW)
    );
    assert_eq!(
        rec.round().unwrap().text.as_deref().map(after_merge),
        Some(text.as_str())
    );
    assert_eq!(started(&r), 0);

    // 5. Its answer: the next link, on the same branch and pull request, and it may merge.
    let rec = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(rec.run_id, id);
    let (run, env, ann) = job_of(&r, &s, &rec);
    assert_eq!(run.run_id, format!("{id}-c2"));
    assert_eq!(env["REVIEW"], "answer");
    assert_eq!(ann[dc::ANN_REVIEW], "answer");
    assert_eq!(env["AUTO_MERGE"], "true");
    assert_eq!(env["RUN_ID"], id);
    assert_eq!(env["CONTINUATION"], "1");
    assert_eq!(env["BRANCH_SLUG"], "calc");
    assert_eq!(ann[dc::ANN_CONTINUATION_OF], id.as_str());
    assert!(run
        .spec
        .prompt
        .contains(&format!("{}\n\n{}", dc::ROUND_HEADER, "An earlier run")));
    assert!(run.spec.prompt.contains(text.trim()));
    assert!(run
        .spec
        .prompt
        .contains("merges it once every CI run on its exact head"));
    r.svc.note_job(&id, "job-2", "jesse/calc").unwrap();
    push_work(
        &s,
        "jesse/calc",
        "src/calc.rs",
        "fn sum() { /* all */ }\n",
        "Sum every element",
        Some(1),
    );
    let (report, leaks) = r
        .svc
        .cloud_report_marks(
            "job-2",
            "Done.\n".into(),
            RunStatus::Reported,
            Some("https://github.com/o/n/pull/1"),
        )
        .await;
    assert!(leaks.is_empty(), "{leaks:?}");
    assert!(report.contains("Review note: [["), "{report}");
    let mut end = ended("job-2", RunStatus::Reported, "Inbox/x-run-s-calc-c2.md");
    end.leaks = leaks;
    let rec = r.svc.cloud_ended(&end).unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    assert_eq!(rec.reviews[0].status, ReviewStatus::Answered);
    assert_eq!(rec.cloud.as_ref().unwrap().jobs, ["job-1", "job-2"]);
    // Reviewed once: a reply is a further link too, and is not reviewed again.
    r.svc.reply(&id, "One more thing.").unwrap();
    let rec = r.svc.take_for_cloud(&s.notes()).unwrap();
    let (run, env, _) = job_of(&r, &s, &rec);
    assert_eq!(
        (run.run_id.as_str(), env["REVIEW"].as_str()),
        (format!("{id}-c3").as_str(), "answer")
    );
    assert!(run.spec.prompt.contains("One more thing."));
    assert_eq!(lock(&reviewer.calls).len(), 1);
}

#[tokio::test]
async fn an_unreviewed_cloud_run_merges_as_today() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![]);
    let r = rig_reviewing(&s, &["codex-write"], reviewer.clone());
    let id = r
        .svc
        .create_on(&free_reviewed("plain", "none"), merging())
        .unwrap()
        .run_id;
    let rec = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert!(rec.reviewer_ids().is_empty());
    let (run, env, ann) = job_of(&r, &s, &rec);
    assert_eq!(run.review, None);
    assert!(!env.contains_key("REVIEW"), "{env:?}");
    assert!(ann.get(dc::ANN_REVIEW).is_none());
    assert_eq!(env["AUTO_MERGE"], "true");
    assert!(run
        .spec
        .prompt
        .contains("merges it once every CI run on its exact head"));
    r.svc.note_job(&id, "job-p", "jesse/plain").unwrap();
    let rec = r
        .svc
        .cloud_ended(&ended(
            "job-p",
            RunStatus::Reported,
            "Inbox/x-run-s-plain.md",
        ))
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    settle(&r).await;
    assert!(lock(&reviewer.calls).is_empty());
    assert!(r.svc.get(&id).unwrap().reviews.is_empty());
}

#[tokio::test]
async fn a_leak_in_a_cloud_answer_leads_its_report_as_on_the_studio() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig_reviewing(
        &s,
        &[],
        FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]),
    );
    let id = r
        .svc
        .create_on(&free_reviewed("leak", "codex-write"), merging())
        .unwrap()
        .run_id;
    r.svc.take_for_cloud(&s.notes()).unwrap();
    r.svc.note_job(&id, "job-1", "jesse/leak").unwrap();
    push_work(&s, "jesse/leak", "src/calc.rs", "a\n", "Add calc", Some(4));
    r.svc
        .cloud_ended(&ended("job-1", RunStatus::Reported, "Inbox/a.md"))
        .unwrap();
    settle(&r).await;
    r.svc.take_for_cloud(&s.notes()).unwrap();
    r.svc.note_job(&id, "job-2", "jesse/leak").unwrap();
    let head = push_work(
        &s,
        "jesse/leak",
        "src/calc.rs",
        "b // the reviewer was right\n",
        "Fix F1 from the code review",
        Some(4),
    );
    let (report, leaks) = r
        .svc
        .cloud_report_marks(
            "job-2",
            "Fixed.\n".into(),
            RunStatus::Reported,
            Some("https://github.com/o/n/pull/4"),
        )
        .await;
    let short = &head[..7];
    // The Studio's own leak test expects exactly these two places and this first line.
    assert_eq!(
        leaks,
        [
            format!("commit {short} message: F1, code review"),
            "src/calc.rs (added lines): reviewer".to_string()
        ]
    );
    assert!(
        report.starts_with(&format!(
            "REVIEW LEAK: commit {short} message: F1, code review; src/calc.rs (added lines): \
         reviewer\n\nFixed.\n"
        )),
        "{report}"
    );
    assert!(!r.svc.settings.run_dir(&id).join(REVIEW_ANSWER_DIR).exists());
    let mut end = ended("job-2", RunStatus::Reported, "Inbox/b.md");
    end.leaks = leaks.clone();
    let rec = r.svc.cloud_ended(&end).unwrap();
    assert_eq!(rec.reviews[0].leaks, leaks);
    assert_eq!(rec.status, RunStatus::Reported, "a leak blocks nothing");
}

// ---- ONE RULE, TWO HOSTS ----------------------------------------------------------------------

/// The reviewer default and its checks have one implementation: the same starts, once for the
/// Studio and once for the cloud, resolve the same reviewers from the same places, or are
/// refused with the same words.
#[tokio::test]
async fn the_studio_and_the_cloud_resolve_reviewers_by_one_rule() {
    let s = Scratch::new();
    vault_fixture(&s);
    let d = s.notes().join("Projects/drafts");
    for (name, extra) in [
        ("dflt", ""),
        ("named", "devjob-reviewer: glm\n"),
        ("off", "devjob-reviewer: none\n"),
        ("sickly", "devjob-reviewer: sick\n"),
        ("many", "devjob-reviewer: [codex-write, glm]\n"),
    ] {
        std::fs::write(
            d.join(format!("{name}.md")),
            loose(&format!("devjob-host: any\n{extra}")),
        )
        .unwrap();
    }
    let r = rig_reviewing(&s, &["codex-write", "glm"], FakeReviewer::answering(vec![]));
    let at = |name: &str| by_draft(&format!("Projects/drafts/{name}.md"));
    let cases: Vec<StartRequest> = vec![
        at("dflt"),
        at("named"),
        at("off"),
        at("sickly"),
        at("many"),
        StartRequest {
            reviewer: Some("glm".into()),
            ..at("off")
        },
        StartRequest {
            reviewer: Some("nobody".into()),
            ..at("dflt")
        },
        StartRequest {
            review_focus: Some("bounds".into()),
            ..at("off")
        },
        StartRequest {
            review_focus: Some("bounds".into()),
            ..at("dflt")
        },
    ];
    let outcome = |res: Result<StartedRun, Refusal>| match res {
        Ok(st) => {
            let rec = r.svc.get(&st.run_id).unwrap();
            Ok((
                rec.reviewer_ids(),
                rec.reviewer_label.clone(),
                rec.reviewers_source.clone(),
                rec.reviewers_skipped.clone(),
                rec.review_focus.clone(),
            ))
        }
        Err(e) => Err(e.message().to_string()),
    };
    for req in cases {
        let studio = outcome(r.svc.create_on(&req, None));
        let cloud = outcome(r.svc.create_on(&req, Some(CloudPart::default())));
        assert_eq!(studio, cloud, "{req:?}");
    }
    // And the default really is the default on the cloud.
    let st = r
        .svc
        .create_on(&at("dflt"), Some(CloudPart::default()))
        .unwrap();
    assert_eq!(
        r.svc.get(&st.run_id).unwrap().reviewer_ids(),
        ["codex-write", "glm"]
    );
}

/// The review prompt and the hand off have one implementation: a Studio run and a cloud run
/// with the same task and the same change are reviewed with the same prompt (but for the head
/// commit's id) and handed the same findings and rules, each ending with who merges.
#[tokio::test]
async fn a_studio_run_and_a_cloud_run_are_reviewed_and_handed_off_alike() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into()), Ok(TWO_FINDINGS.into())]);
    let r = rig_reviewing(&s, &[], reviewer.clone());
    // On the Studio: its worktree.
    let studio = r
        .svc
        .start(free_reviewed("here", "codex-write"))
        .await
        .unwrap()
        .run_id;
    let studio_head =
        super::review::commit(&r, &studio, "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, &studio, 0, Some("Done.\n"), "");
    settle(&r).await;
    // On the cloud: its pushed branch.
    let cloud = r
        .svc
        .create_on(&free_reviewed("there", "codex-write"), merging())
        .unwrap()
        .run_id;
    r.svc.take_for_cloud(&s.notes()).unwrap();
    r.svc.note_job(&cloud, "job-t", "jesse/there").unwrap();
    let cloud_head = push_work(
        &s,
        "jesse/there",
        "src/calc.rs",
        "fn sum() {}\n",
        "Add the sum",
        None,
    );
    r.svc
        .cloud_ended(&ended("job-t", RunStatus::Reported, "Inbox/t.md"))
        .unwrap();
    settle(&r).await;

    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0].prompt.replace(&studio_head, "HEAD"),
        calls[1].prompt.replace(&cloud_head, "HEAD")
    );
    let (a, b) = (r.svc.get(&studio).unwrap(), r.svc.get(&cloud).unwrap());
    assert_eq!(a.round().unwrap().auto, b.round().unwrap().auto);
    // The same findings and rules; only the finish differs: the Studio run is told its own
    // merge decision, the cloud run keeps the finish it always had.
    assert_eq!(
        a.round().unwrap().text.as_deref().map(after_merge),
        Some(handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE)).as_str())
    );
    assert_eq!(
        b.round().unwrap().text.as_deref().map(after_merge),
        Some(handoff_reply(&findings(), Some(HANDOFF_FINISH_CLOUD)).as_str())
    );
    // Each goes on where it runs: the Studio's on its runner, the cloud's to the cloud.
    assert_eq!(a.status, RunStatus::Running);
    assert_eq!(b.status, RunStatus::Queued);
    assert!(b.on_cloud());
}

// ---- NO MERGE BEFORE THE REVIEW, ON THE CLOUD (DJ48) ----------------------------------------

/// The reworded sentence of a held Job of a run that will merge.
const HELD_WILL_MERGE: &str = "and leaves it open as a draft for a further round of this run, \
which merges it once every CI run on its head is green";

/// Round 1 holds; a reply round before the review was answered holds too (`continue-hold`, no
/// `AUTO_MERGE`, the reworded paragraph); the hand off answers, with the merge decision intact.
#[tokio::test]
async fn every_cloud_round_before_the_answer_is_held_and_the_answer_merges() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]);
    let r = rig_reviewing(&s, &[], reviewer.clone());
    let id = r
        .svc
        .create_on(&free_reviewed("hold", "codex-write"), merging())
        .unwrap()
        .run_id;

    // 1. Round 1: held, and it says the run merges later, not that it never does.
    let rec = r.svc.take_for_cloud(&s.notes()).unwrap();
    let (run, env, ann) = job_of(&r, &s, &rec);
    assert_eq!(run.review, Some(dc::ReviewMode::Hold));
    assert_eq!(env["REVIEW"], "hold");
    assert_eq!(env["AUTO_MERGE"], "");
    assert_eq!(ann[dc::ANN_MERGE], "true");
    assert!(
        run.spec.prompt.contains(HELD_WILL_MERGE),
        "{}",
        run.spec.prompt
    );
    assert!(!run.spec.prompt.contains("this run does not merge"));

    // 2. It asks a question and pushed nothing: no review yet. The reply round is held.
    r.svc.note_job(&id, "job-1", "jesse/hold").unwrap();
    let mut end = ended("job-1", RunStatus::NeedsYou, "Inbox/x-run-s-hold.md");
    end.no_work = true;
    let rec = r.svc.cloud_ended(&end).unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert!(rec.reviews.is_empty());
    let out = r.svc.reply_to(&id, "Use main.").unwrap();
    assert!(!out.held_for_review);
    let rec = r.svc.take_for_cloud(&s.notes()).unwrap();
    let (run, env, ann) = job_of(&r, &s, &rec);
    assert_eq!(run.review, Some(dc::ReviewMode::ContinueHold));
    assert_eq!(env["REVIEW"], "continue-hold");
    assert_eq!(ann[dc::ANN_REVIEW], "continue-hold");
    assert_eq!(env["AUTO_MERGE"], "", "a held round never merges");
    assert_eq!(ann[dc::ANN_MERGE], "true", "the decision rides on");
    assert_eq!(run.merge, MergeDecision::AtGreen);
    assert!(run.spec.prompt.contains(HELD_WILL_MERGE));
    assert!(run.spec.prompt.contains("Use main."));
    assert_eq!(
        dc::ReviewMode::parse("continue-hold"),
        Some(dc::ReviewMode::ContinueHold)
    );

    // 3. That round pushes its work: the review starts, and its hand off is the answer.
    r.svc.note_job(&id, "job-2", "jesse/hold").unwrap();
    push_work(
        &s,
        "jesse/hold",
        "src/calc.rs",
        "fn sum() {}\n",
        "Add the sum",
        Some(2),
    );
    let rec = r
        .svc
        .cloud_ended(&ended(
            "job-2",
            RunStatus::Reported,
            "Inbox/x-run-s-hold-c2.md",
        ))
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing);
    settle(&r).await;
    let rec = r.svc.take_for_cloud(&s.notes()).unwrap();
    let (run, env, _) = job_of(&r, &s, &rec);
    assert_eq!(run.review, Some(dc::ReviewMode::Answer));
    assert_eq!(env["REVIEW"], "answer");
    assert_eq!(env["AUTO_MERGE"], "true");
    assert!(run
        .spec
        .prompt
        .contains("merges it once every CI run on its exact head"));
    assert!(!run.spec.prompt.contains(HELD_WILL_MERGE));
}

/// A held Job of a run that may not merge keeps today's wording.
#[test]
fn a_held_job_of_a_run_that_never_merges_says_so_as_before() {
    let held = |m: &MergeDecision| dc::cloud_paragraph("s-x", "o/n", "jesse/x", m, true);
    assert!(held(&MergeDecision::AtGreen).contains(HELD_WILL_MERGE));
    assert!(
        held(&MergeDecision::No).contains("and leaves it open for Jeremy: this run does not merge")
    );
    assert!(held(&MergeDecision::Denied("o/*".into()))
        .contains("is on the merge deny list (o/*), so it never merges automatically"));
    assert!(
        dc::cloud_paragraph("s-x", "o/n", "jesse/x", &MergeDecision::AtGreen, false)
            .contains("and merges it once every CI run on its exact head commit has passed")
    );
}

/// A cloud review that fails and whose retry fails asks Jeremy: no Job, no merge.
#[tokio::test]
async fn a_cloud_review_that_cannot_run_asks_jeremy_and_makes_no_job() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::per_reviewer(
        vec![
            ("glm", vec![Err("E1".into())]),
            ("kimi", vec![Err("E2".into())]),
        ],
        None,
    );
    let r = rig_reviewing(&s, &[], reviewer.clone());
    let id = r
        .svc
        .create_on(&free_reviewed("blk", "glm"), merging())
        .unwrap()
        .run_id;
    r.svc.take_for_cloud(&s.notes()).unwrap();
    r.svc.note_job(&id, "job-1", "jesse/blk").unwrap();
    push_work(&s, "jesse/blk", "src/calc.rs", "a\n", "Add calc", Some(3));
    r.svc
        .cloud_ended(&ended("job-1", RunStatus::Reported, "Inbox/x-run-s-blk.md"))
        .unwrap();
    settle(&r).await;
    settle(&r).await;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.rounds.len(), 1);
    assert!(r.svc.take_for_cloud(&s.notes()).is_none(), "no Job");
    let p = lock(&r.rec.pushes).clone();
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(
        p[0].1,
        "Work in o/n (s-blk) · NEEDS YOU: the review of this run could not run (glm: E1; kimi: E2). Nothing was \
         merged. Reply to run the review again. · just now · no round running · cloud"
    );
}

// ---- THE STANDING REVIEW AND MERGE PARAGRAPH ON THE CLOUD -----------------------------------

/// A record of a cloud run on `repo`, reviewed, at round `rounds`, the last of them `auto`.
fn cloud_record(repo: &str, rounds: u32, auto: Option<&str>, handed_off: bool) -> RunRecord {
    let mut rec = RunRecord {
        run_id: "s-wf".into(),
        repo: repo.into(),
        branch: "jesse/wf".into(),
        reviewer: Some("glm".into()),
        reviewers: vec!["glm".into()],
        cloud: Some(CloudPart {
            merge: Some(true),
            jobs: (1..rounds).map(|n| format!("job-{n}")).collect(),
            ..CloudPart::default()
        }),
        ..RunRecord::default()
    };
    for n in 1..=rounds {
        rec.rounds.push(Round {
            n,
            text: (n > 1).then(|| format!("Round {n}.")),
            auto: (n == rounds).then(|| auto.map(str::to_string)).flatten(),
            finished_at: (n < rounds).then(|| "2026-12-03T00:00:00Z".to_string()),
            ..Round::default()
        });
    }
    if handed_off {
        rec.reviews.push(crate::hostrun::review::Review {
            n: 1,
            reviewer: "glm".into(),
            origin: crate::hostrun::review::ORIGIN_START.into(),
            status: ReviewStatus::HandedOff,
            answer_round: Some(rounds),
            ..Default::default()
        });
    }
    rec
}

#[test]
fn a_listed_repositorys_cloud_jobs_carry_the_paragraph_once_with_the_cloud_line() {
    use crate::hostrun::review::{
        WHO_MERGES_CLOUD, WHO_MERGES_STUDIO, WORKFLOW_MARKER, WORKFLOW_PARAGRAPH,
    };
    let list: Vec<String> = crate::hostrun::review::DEFAULT_WORKFLOW_REPOS
        .iter()
        .map(|r| r.to_string())
        .collect();
    let job = |rec: &RunRecord, section: &str, merge: MergeDecision, list: &[String]| {
        dc::record_job(
            rec,
            section,
            merge,
            crate::devjob::Agent::Claude,
            120,
            None,
            list,
        )
        .unwrap()
    };
    let tail = format!("{WORKFLOW_PARAGRAPH}\n\n{WHO_MERGES_CLOUD}");
    let trovato = "jeremyandrews/trovato";
    for (rec, mode) in [
        (cloud_record(trovato, 1, None, false), dc::ReviewMode::Hold),
        (
            cloud_record(trovato, 2, None, false),
            dc::ReviewMode::ContinueHold,
        ),
        (
            cloud_record(trovato, 3, Some(crate::hostrun::review::AUTO_REVIEW), true),
            dc::ReviewMode::Answer,
        ),
    ] {
        let run = job(&rec, "Do it.", MergeDecision::AtGreen, &list);
        assert_eq!(run.review, Some(mode));
        let p = &run.spec.prompt;
        assert_eq!(p.matches(WORKFLOW_MARKER).count(), 1, "{mode:?}: {p}");
        assert!(p.contains(&tail), "{mode:?}");
        assert!(!p.contains(WHO_MERGES_STUDIO), "{mode:?}");
    }
    // A listed repository whose decision is not to merge gets none.
    for merge in [
        MergeDecision::No,
        MergeDecision::Denied("jeremyandrews/*".into()),
    ] {
        let run = job(
            &cloud_record(trovato, 1, None, false),
            "Do it.",
            merge,
            &list,
        );
        assert!(!run.spec.prompt.contains(WORKFLOW_MARKER));
    }
    // A repository outside the list gets none.
    for repo in ["tag1consulting/goose", "jeremyandrews/k3s"] {
        let run = job(
            &cloud_record(repo, 1, None, false),
            "Do it.",
            MergeDecision::AtGreen,
            &list,
        );
        assert!(!run.spec.prompt.contains(WORKFLOW_MARKER), "{repo}");
    }
    // A prompt that carries it already: no second copy, no host line.
    let carried = format!("Do it.\n\n{WORKFLOW_PARAGRAPH}\n");
    let run = job(
        &cloud_record(trovato, 1, None, false),
        &carried,
        MergeDecision::AtGreen,
        &list,
    );
    assert_eq!(run.spec.prompt.matches(WORKFLOW_MARKER).count(), 1);
    assert!(!run.spec.prompt.contains(WHO_MERGES_CLOUD));
    // An empty list appends nothing.
    let run = job(
        &cloud_record(trovato, 1, None, false),
        "Do it.",
        MergeDecision::AtGreen,
        &[],
    );
    assert!(!run.spec.prompt.contains(WORKFLOW_MARKER));
}
