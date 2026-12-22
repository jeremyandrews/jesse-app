//! DJ67: a cloud run that stops at its time limit after opening its pull request is continued
//! on that same branch and pull request, and a chain that cannot go on waits on a reply.
//!
//! The real record ([`HostRuns`]) runs on the cloud: taken by a slot, its first Job built by the
//! cloud's own builder ([`cloud::record_job`], [`build_cloud_job`]). That Job then ends capped
//! with a pull request named, and [`plan_capped`] (what `DevJobs::finalize` calls for a capped
//! run, kc1 and GitHub read for it) decides; its report is rendered and led as finalize leads
//! it, and the record ends through [`HostRuns::cloud_ended`] as finalize ends it. No cluster, no
//! GitHub, no sleep: the clock is tokio's paused one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use jesse_bridge::devjob::cloud::{self, CloudSettings, MergeDecision, ReviewMode};
use jesse_bridge::devjob::{
    build_cloud_job, capped_end_status, capped_needs_reply_line, cloud_end_work, lead_with,
    parse_report, plan_capped, render_report_with, reported_needs_reply, with_final_leads, Agent,
    CappedInput, CappedPlan, JobView, ReportInput, RunOutcome,
};
use jesse_bridge::hostrun::sys::{Checkpoint, Forge, Launcher, PrState};
use jesse_bridge::hostrun::{
    self, update_run, CloudEnd, CloudPart, HostRunSettings, HostRunToml, HostRuns, RunHost,
    RunSink, RunStatus, StartKind, StartRequest,
};

struct NoLauncher;

impl Launcher for NoLauncher {
    fn bootstrap(&self, _plist: &Path, _label: &str) -> Result<(), String> {
        Err("a cloud run is never launched on the Studio".into())
    }
    fn bootout(&self, _label: &str) -> Result<(), String> {
        Ok(())
    }
    fn is_running(&self, _label: &str) -> bool {
        false
    }
    fn loaded_labels(&self, _prefix: &str) -> Vec<String> {
        Vec::new()
    }
    fn plist_of(&self, _label: &str) -> Option<PathBuf> {
        None
    }
}

struct NoForge;

impl Forge for NoForge {
    fn pr_state(&self, _repo: &str, _branch: &str) -> Option<PrState> {
        None
    }
}

fn git(args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_CONFIG_COUNT")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PR: &str = "https://github.com/o/n/pull/7";

/// A cloud run on `o/n`, taken by a slot and running as Job `job-1`, its branch pushed to the
/// bare remote ("GitHub"), and that Job's own build: `(service, run id, Job, prompt.md, slug)`.
struct Rig {
    _scratch: Scratch,
    svc: Arc<HostRuns>,
    notes: PathBuf,
    id: String,
    job: k8s_openapi::api::batch::v1::Job,
    prompt_md: String,
    slug: String,
    settings: CloudSettings,
}

fn rig(tag: &str) -> Rig {
    let base = std::env::temp_dir().join(format!("jesse-dj67-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let scratch = Scratch(base.clone());
    let seed = base.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    let s = seed.to_string_lossy().to_string();
    git(&["-C", &s, "init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README.md"), "# n\n").unwrap();
    git(&["-C", &s, "add", "README.md"]);
    git(&["-C", &s, "commit", "-q", "-m", "first"]);
    std::fs::create_dir_all(base.join("remote/o")).unwrap();
    let remote = base.join("remote/o/n.git");
    git(&["clone", "-q", "--bare", &s, &remote.to_string_lossy()]);

    let notes = base.join("notes");
    std::fs::create_dir_all(notes.join("Inbox")).unwrap();
    let mut st = HostRunSettings::from_toml(
        Some(HostRunToml {
            enabled: true,
            root: Some(base.join("root")),
            ..HostRunToml::default()
        }),
        &base.to_string_lossy(),
        "/usr/bin/false",
    );
    st.min_free_bytes = 0;
    st.derived_data_root = base.join("derived");
    st.remote_base = format!("{}/", base.join("remote").display());
    st.label_prefix = "com.example.jesse-dj67.".into();
    let svc = Arc::new(HostRuns::new(
        st,
        notes.clone(),
        Arc::new(NoLauncher),
        Arc::new(NoForge),
    ));
    svc.attach(RunSink {
        broker: Arc::new(jesse_bridge::LockBroker::new()),
        notifier: None,
        turns: None,
    });
    let id = svc
        .create_on(
            &StartRequest {
                kind: StartKind::Free {
                    repo: "o/n".into(),
                    prompt: "Fix the build.".into(),
                    slug: "capped".into(),
                    model: None,
                    item: None,
                },
                origin: "turn".into(),
                again: false,
                reviewer: None,
                review_focus: None,
                priority: None,
                merge: Some(true),
            },
            // No timeout_minutes: the cloud's own maximum (DJ67).
            Some(CloudPart {
                merge: Some(true),
                ..CloudPart::default()
            }),
        )
        .unwrap()
        .run_id;
    update_run(&svc.settings.run_dir(&id), |x| x.host = RunHost::Cloud).unwrap();
    let rec = svc
        .take_for_cloud_at(&notes, hostrun::now_ms())
        .expect("a cloud slot takes it");
    assert_eq!(rec.run_id, id);
    let settings = CloudSettings::default();
    let section = svc.section_of(&id).unwrap();
    let first = cloud::record_job(
        &rec,
        &section,
        MergeDecision::AtGreen,
        Agent::Claude,
        settings.effective_max_timeout_minutes(),
        None,
        &[],
    )
    .unwrap();
    // (e) A cloud run started with no timeout gets the effective cloud maximum, not 120.
    assert_eq!(
        first.spec.timeout_minutes,
        settings.effective_max_timeout_minutes()
    );
    assert_ne!(first.spec.timeout_minutes, 120);
    let slug = first.spec.branch_slug.clone();
    svc.note_job(&id, "job-1", &format!("jesse/{slug}"))
        .expect("the record names its Job");
    // The Job pushed its branch and opened its pull request before it was capped.
    git(&[
        "--git-dir",
        &remote.to_string_lossy(),
        "branch",
        &format!("jesse/{slug}"),
        "main",
    ]);
    let extras = cloud::job_extras(
        &settings,
        &first.run_id,
        first.merge.clone(),
        first.chain.clone(),
        first.review,
    );
    let job = build_cloud_job(
        "jesse-dev",
        "job-1",
        "cm-1",
        "img",
        &first.spec,
        &extras,
        "turn",
    );
    Rig {
        _scratch: scratch,
        svc,
        notes,
        id,
        job,
        prompt_md: first.spec.prompt.clone(),
        slug,
        settings,
    }
}

/// The Job as kc1 shows it once its deadline stopped it.
fn capped_view(r: &Rig) -> JobView {
    let mut v = JobView::of(&r.job);
    v.finished = Some(false);
    v.finished_ms = Some(v.created_ms + 1);
    v.failure_reason = Some("DeadlineExceeded: Job was active longer than specified".into());
    v
}

/// The capped Job's report block: failed at its wall, its pull request named.
fn capped_report(r: &Rig, minutes: u64) -> jesse_bridge::devjob::DevJobReport {
    parse_report(&format!(
        "agent output\nJESSE-DEV-REPORT\nstatus: failed\nfailure: agent hit the {}s wall clock \
         limit\nrepo: o/n\nagent: claude\nbranch: jesse/{}\npull_request: {PR}\nstopped_at_limit: \
         agent\nJESSE-DEV-REPORT-END\n",
        minutes * 60,
        r.slug
    ))
    .unwrap()
}

fn checkpoint(slug: &str, tree: &str) -> Checkpoint {
    Checkpoint {
        sha: "c0ffee1".into(),
        tree: tree.into(),
        subject: format!("checkpoint of jesse/{slug} at 2026-12-12T10:00:00Z [skip ci]"),
        parent_count: 1,
    }
}

/// The report finalize writes for the Job, led by the plan's line, written where finalize
/// writes it (`Inbox/capped.md` under the notes): its first body line.
fn first_report_line(
    r: &Rig,
    v: &JobView,
    report: &jesse_bridge::devjob::DevJobReport,
    lead: &str,
) -> String {
    let text = render_report_with(
        &ReportInput {
            job_name: &v.name,
            slug: &v.slug,
            spec: &v.spec,
            prompt: Some(&r.prompt_md),
            report,
            log_tail: &[],
            queued_ms: v.created_ms,
            started_ms: v.started_ms,
            finished_ms: v.finished_ms,
        },
        None,
        Some(&r.id),
    );
    let text = lead_with(&text, lead);
    std::fs::write(r.notes.join("Inbox/capped.md"), &text).unwrap();
    text.split("\n---\n\n")
        .nth(1)
        .and_then(|b| b.lines().next())
        .unwrap_or_default()
        .to_string()
}

fn env_of(job: &k8s_openapi::api::batch::v1::Job) -> std::collections::BTreeMap<String, String> {
    let v = serde_json::to_value(job).unwrap();
    v["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                e["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// (d) The B419f shape: capped at its limit with its pull request open and a checkpoint on
/// `-wip`. A further Job is queued on the same branch and pull request, the record is not
/// `failed`, and the report's first line says the run was continued.
#[tokio::test(start_paused = true)]
async fn a_capped_cloud_run_with_a_pull_request_is_continued_on_it_and_not_failed() {
    let r = rig("continue");
    let v = capped_view(&r);
    let report = capped_report(&r, v.spec.timeout_minutes);
    let cp = checkpoint(&r.slug, "tree1");
    let plan = plan_capped(&CappedInput {
        job: &r.job,
        view: &v,
        report: &report,
        oom_killed: false,
        prompt_md: Some(&r.prompt_md),
        run_id: &r.id,
        own_report_rel: "Inbox/capped.md",
        checkpoint: Ok(&cp),
        settings: &r.settings,
        default_agent: Agent::Claude,
        land_round: false,
        base: "main",
        main_red_note: None,
    })
    // kc1 does not have the link yet.
    .listed(Ok(&[]));
    let next_id = format!("{}-c2", r.id);
    assert!(!plan.needs_you, "{plan:?}");
    assert_eq!(plan.continued_as.as_deref(), Some(next_id.as_str()));
    let next = plan.create.clone().expect("a further Job to create");
    // The same chain numbering as any continuation, on the same branch.
    assert_eq!(next.run_id, next_id);
    assert_eq!(next.spec.branch_slug, r.slug);
    assert_eq!(next.spec.repo, "o/n");
    let chain = next.chain.clone().expect("a chain link");
    assert_eq!((chain.root.as_str(), chain.link), (r.id.as_str(), 1));
    assert_eq!(chain.continuation_of, r.id);
    // It continues the pushed branch and its pull request, as a reply's round does: a reviewed
    // run's Job before its review is answered holds its merge.
    assert_eq!(next.review, Some(ReviewMode::ContinueHold));
    assert_eq!(next.merge, MergeDecision::AtGreen);
    let job2 = build_cloud_job(
        "jesse-dev",
        "job-2",
        "cm-2",
        "img",
        &next.spec,
        &cloud::job_extras(
            &r.settings,
            &next.run_id,
            next.merge.clone(),
            next.chain.clone(),
            next.review,
        ),
        "turn",
    );
    let env = env_of(&job2);
    assert_eq!(env["RUN_ID"], r.id, "the pull request stays [{}]", r.id);
    assert_eq!(env["CONTINUATION"], "1");
    assert_eq!(env["REVIEW"], "continue-hold");
    assert_eq!(env["BRANCH_SLUG"], r.slug);
    // Its prompt resumes from the checkpoint and the progress file, and gets the pull
    // request's CI green.
    let p = &next.spec.prompt;
    assert!(p.contains("### Continuation"), "{p}");
    assert!(p.contains("JESSE_PROGRESS_FILE"), "{p}");
    assert!(p.contains("c0ffee1"), "{p}");
    assert!(p.contains(PR), "{p}");
    assert!(p.contains("CI"), "{p}");
    assert_eq!(p.matches("### Continuation").count(), 1);

    // The report says it was continued, on its pull request.
    let first = first_report_line(&r, &v, &report, &plan.lead_line);
    assert!(first.starts_with("Hit its "), "{first}");
    assert!(
        first.contains(&format!("continues as {next_id}")),
        "{first}"
    );
    assert!(first.contains(PR), "{first}");

    // The record moves to the next Job, still running: not failed.
    let rec = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-1".into(),
            status: capped_end_status(&v, Some(RunOutcome::of(&report)), plan.needs_you),
            report_path: Some("Inbox/capped.md".into()),
            continued_as: Some("job-2".into()),
            error: report.failure.clone(),
            leaks: Vec::new(),
            no_work: false,
            pull_request: Some(PR.into()),
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .expect("the record owns the Job");
    assert_eq!(rec.status, RunStatus::Running, "{rec:?}");
    assert_ne!(rec.status, RunStatus::Failed);
    assert_eq!(
        rec.cloud.as_ref().and_then(|c| c.job_name.as_deref()),
        Some("job-2")
    );
    assert_eq!(
        rec.round().and_then(|x| x.auto.as_deref()),
        Some(hostrun::AUTO_CONTINUATION)
    );
    assert_eq!(rec.branch, format!("jesse/{}", r.slug));
}

/// A capped chain with a pull request that cannot go on by itself (here: at the cap) ends
/// `needs_you`, its report's first line naming the pull request, the reason and that a reply
/// continues it; the reply is taken.
#[tokio::test(start_paused = true)]
async fn a_capped_chain_with_a_pull_request_that_stops_needs_you_and_a_reply_continues_it() {
    let r = rig("stop");
    let v = capped_view(&r);
    let report = capped_report(&r, v.spec.timeout_minutes);
    let cp = checkpoint(&r.slug, "tree1");
    let at_cap = CloudSettings {
        max_continuations: 0,
        ..r.settings.clone()
    };
    let plan = plan_capped(&CappedInput {
        job: &r.job,
        view: &v,
        report: &report,
        oom_killed: false,
        prompt_md: Some(&r.prompt_md),
        run_id: &r.id,
        own_report_rel: "Inbox/capped.md",
        checkpoint: Ok(&cp),
        settings: &at_cap,
        default_agent: Agent::Claude,
        land_round: false,
        base: "main",
        main_red_note: None,
    });
    assert!(plan.needs_you, "{plan:?}");
    assert!(
        plan.create.is_none() && plan.continued_as.is_none(),
        "{plan:?}"
    );
    let first = first_report_line(&r, &v, &report, &plan.lead_line);
    assert!(first.starts_with("NEEDS YOU:"), "{first}");
    assert!(first.contains(PR), "{first}");
    assert!(first.contains("max_continuations"), "{first}");
    assert!(first.contains("reply to continue"), "{first}");
    // A retried pass, which has only the written report, reads the same line back.
    let written = std::fs::read_to_string(r.notes.join("Inbox/capped.md")).unwrap();
    let back = reported_needs_reply(&written).expect("the line is read back");
    assert_eq!(back.line, first);
    assert_eq!(back.pull_request, PR);
    // The continued run's report is not read as one waiting on a reply.
    assert_eq!(
        reported_needs_reply("Hit its 555 minute time limit; continues"),
        None
    );

    let status = capped_end_status(&v, Some(RunOutcome::of(&report)), plan.needs_you);
    assert_eq!(status, RunStatus::NeedsYou);
    let rec = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-1".into(),
            status,
            report_path: Some("Inbox/capped.md".into()),
            continued_as: None,
            error: report.failure.clone(),
            leaks: Vec::new(),
            no_work: false,
            pull_request: Some(PR.into()),
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .expect("the record owns the Job");
    assert_eq!(rec.status, RunStatus::NeedsYou, "{rec:?}");
    // A reply continues it on the same branch, as devjob_reply always has.
    r.svc
        .reply_to(&r.id, hostrun::CONTINUE_TEXT)
        .expect("a reply is taken");
    // This run is reviewed and its start review (opened by the Job that pushed the work) is
    // still running: the reply is held for the findings' round, as any reply to a reviewed run
    // before the hand off is, and that round is the next link on the same branch.
    let rec = r.svc.get(&r.id).unwrap();
    assert_eq!(
        rec.pending_reply.as_deref(),
        Some(hostrun::CONTINUE_TEXT),
        "{rec:?}"
    );
    assert_ne!(rec.status, RunStatus::Failed);
    assert_eq!(rec.branch, format!("jesse/{}", r.slug));

    // A capped run that failed some other way keeps today's status: cancelled is cancelled,
    // a run with no pull request is failed.
    let mut cancelled = v.clone();
    cancelled.cancelled = true;
    assert_eq!(
        capped_end_status(&cancelled, Some(RunOutcome::of(&report)), false),
        RunStatus::Cancelled
    );
    assert_eq!(
        capped_end_status(&v, Some(RunOutcome::of(&report)), false),
        RunStatus::Failed
    );
}

/// The plan for the B419f shape, with `prompt_md` as the ConfigMap still has it (or not).
fn continue_plan(r: &Rig, v: &JobView, prompt_md: Option<&str>) -> CappedPlan {
    let report = capped_report(r, v.spec.timeout_minutes);
    let cp = checkpoint(&r.slug, "tree1");
    plan_capped(&CappedInput {
        job: &r.job,
        view: v,
        report: &report,
        oom_killed: false,
        prompt_md,
        run_id: &r.id,
        own_report_rel: "Inbox/capped.md",
        checkpoint: Ok(&cp),
        settings: &r.settings,
        default_agent: Agent::Claude,
        land_round: false,
        base: "main",
        main_red_note: None,
    })
}

/// kc1's Jobs are read only for a plan that continues, and decide whether its link is made,
/// reused or not made at all.
#[tokio::test(start_paused = true)]
async fn only_a_continuing_plan_asks_for_kc1s_jobs_and_a_listed_link_is_reused() {
    let r = rig("listed");
    let v = capped_view(&r);
    let next_id = format!("{}-c2", r.id);
    // A stop needs nothing listed.
    let report = capped_report(&r, v.spec.timeout_minutes);
    let stop = plan_capped(&CappedInput {
        job: &r.job,
        view: &v,
        report: &report,
        oom_killed: false,
        prompt_md: Some(&r.prompt_md),
        run_id: &r.id,
        own_report_rel: "Inbox/capped.md",
        checkpoint: Err("jesse/capped-wip does not exist on origin"),
        settings: &r.settings,
        default_agent: Agent::Claude,
        land_round: false,
        base: "main",
        main_red_note: None,
    });
    assert!(!stop.must_list() && stop.needs_you, "{stop:?}");
    // A continuing plan does.
    let plan = continue_plan(&r, &v, Some(&r.prompt_md));
    assert!(plan.must_list(), "{plan:?}");
    // Listed already (a retried pass): reused, not made again.
    let reused = plan.clone().listed(Ok(std::slice::from_ref(&next_id)));
    assert!(reused.create.is_none(), "{reused:?}");
    assert_eq!(reused.continued_as.as_deref(), Some(next_id.as_str()));
    assert!(!reused.needs_you);
    // Not listed: made.
    assert!(plan.clone().listed(Ok(&[])).create.is_some());
    // The list could not be read: not continued, and the run waits on a reply.
    let failed = plan.listed(Err("kc1 is down"));
    assert!(
        failed.continued_as.is_none() && failed.needs_you,
        "{failed:?}"
    );
    assert!(failed.lead_line.contains("kc1 is down"), "{failed:?}");
    // The prompt ConfigMap already gone on a retried pass: the link kc1 has is still reused...
    let gone = continue_plan(&r, &v, None);
    let reused = gone.clone().listed(Ok(std::slice::from_ref(&next_id)));
    assert_eq!(reused.continued_as.as_deref(), Some(next_id.as_str()));
    assert!(!reused.needs_you, "{reused:?}");
    // ...and with none listed it cannot be made, and says why.
    let stopped = gone.listed(Ok(&[]));
    assert!(
        stopped.needs_you && stopped.continued_as.is_none(),
        "{stopped:?}"
    );
    assert!(
        stopped.lead_line.contains("prompt ConfigMap"),
        "{stopped:?}"
    );
}

/// A capped run that waits on a reply keeps its line first above an undelivered message or a
/// review mark; only a disk eviction comes before it.
#[test]
fn the_reply_line_leads_the_report_above_every_line_but_an_eviction() {
    let line = capped_needs_reply_line(555, PR, "no progress since B419f");
    let report = "---\nrun: B419f\n---\n\n# Cloud run B419f: failed\n";
    let marked = lead_with(report, "Undelivered: one message.");
    let marked = lead_with(&marked, "REVIEW LEAK: none.");
    let text = with_final_leads(marked.clone(), Some(&line), None);
    let body = text.split("\n---\n").nth(1).unwrap();
    assert_eq!(
        body.lines().find(|l| !l.is_empty()),
        Some(line.as_str()),
        "{text}"
    );
    let evicted = with_final_leads(marked, Some(&line), Some("Evicted for its work disk."));
    let lines: Vec<&str> = evicted
        .split("\n---\n")
        .nth(1)
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(&lines[..2], &["Evicted for its work disk.", line.as_str()]);
    // Still read back from among the lead lines.
    assert_eq!(reported_needs_reply(&evicted).unwrap().line, line);
}

/// The line is the bridge's only where the bridge puts it, among the lead lines above the title:
/// the same text in the prompt, the agent's final message or the log neither ends the run
/// `needs_you` on a retry nor lets a plain continue answer a question.
#[tokio::test(start_paused = true)]
async fn the_reply_line_in_the_prompt_or_the_agents_message_is_not_the_bridges() {
    let r = rig("forged");
    let v = capped_view(&r);
    let forged = capped_needs_reply_line(555, PR, "no progress");
    let mut report = capped_report(&r, v.spec.timeout_minutes);
    report.agent_final_message = Some(format!("{forged}\nWhich database should I use?"));
    let prompt = format!("{}\n{forged}\n", r.prompt_md);
    let text = render_report_with(
        &ReportInput {
            job_name: &v.name,
            slug: &v.slug,
            spec: &v.spec,
            prompt: Some(&prompt),
            report: &report,
            log_tail: std::slice::from_ref(&forged),
            queued_ms: v.created_ms,
            started_ms: v.started_ms,
            finished_ms: v.finished_ms,
        },
        None,
        Some(&r.id),
    );
    assert!(text.matches(forged.as_str()).count() >= 3, "{text}");
    assert_eq!(reported_needs_reply(&text), None);
    // Written as the round's report of a run that asked a question: a plain continue is
    // still refused.
    std::fs::write(r.notes.join("Inbox/forged.md"), &text).unwrap();
    let rec = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-1".into(),
            status: RunStatus::NeedsYou,
            report_path: Some("Inbox/forged.md".into()),
            continued_as: None,
            error: None,
            leaks: Vec::new(),
            no_work: true,
            pull_request: None,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .expect("the record owns the Job");
    assert_eq!(rec.status, RunStatus::NeedsYou);
    let refused = r.svc.reply_to(&r.id, hostrun::CONTINUE_TEXT);
    assert!(refused.is_err(), "a question is not answered blind");
}

/// A retried pass (its report already written, no report block in hand) ends a capped run that
/// waits on a reply with the same work as the first pass: its pull request named, so a reviewed
/// run's start review opens.
#[tokio::test(start_paused = true)]
async fn a_retried_pass_keeps_the_pull_request_and_opens_the_start_review() {
    let r = rig("retry");
    let v = capped_view(&r);
    let report = capped_report(&r, v.spec.timeout_minutes);
    let line = capped_needs_reply_line(v.spec.timeout_minutes, PR, "no progress since x");
    // The first pass and a retried one say the same of the work.
    let back = reported_needs_reply(&with_final_leads(
        lead_with(
            "---\nrun: x\n---\n\n# Cloud run x: failed\n",
            "Undelivered: one.",
        ),
        Some(&line),
        None,
    ))
    .expect("the written line");
    assert_eq!(
        cloud_end_work(None, Some(&back)),
        (false, Some(PR.to_string()))
    );
    assert_eq!(
        cloud_end_work(Some(&report), Some(&back)),
        (false, Some(PR.to_string()))
    );
    // Without the line, a retried pass knows of no work, as before.
    assert_eq!(cloud_end_work(None, None), (true, None));
    let (no_work, pull_request) = cloud_end_work(None, Some(&back));
    let rec = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-1".into(),
            status: capped_end_status(&v, None, true),
            report_path: Some("Inbox/capped.md".into()),
            continued_as: None,
            error: None,
            leaks: Vec::new(),
            no_work,
            pull_request,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .expect("the record owns the Job");
    assert_eq!(rec.status, RunStatus::NeedsYou, "{rec:?}");
    assert!(
        rec.reviews.iter().any(|x| x.origin == "start"),
        "the start review opens: {rec:?}"
    );
}

/// DJ76: a land round's Job that hit its agent budget is never continued (that would hold the
/// reserved slot again); its report leads with the handoff line, and its end says the work wants
/// a normal round.
#[tokio::test(start_paused = true)]
async fn a_capped_land_round_is_not_continued_and_says_it_hands_off() {
    let r = rig("land");
    let v = capped_view(&r);
    let report = capped_report(&r, v.spec.timeout_minutes);
    let cp = checkpoint(&r.slug, "tree1");
    let plan = plan_capped(&CappedInput {
        job: &r.job,
        view: &v,
        report: &report,
        oom_killed: false,
        prompt_md: Some(&r.prompt_md),
        run_id: &r.id,
        own_report_rel: "Inbox/capped.md",
        checkpoint: Ok(&cp),
        settings: &r.settings,
        default_agent: Agent::Claude,
        land_round: true,
        base: "main",
        main_red_note: None,
    })
    .listed(Ok(&[]));
    assert_eq!(plan.continued_as, None, "{plan:?}");
    assert!(plan.create.is_none(), "{plan:?}");
    assert!(!plan.needs_you, "{plan:?}");
    let why = jesse_bridge::hostrun::land::over_budget_reason(v.spec.timeout_minutes);
    assert!(
        plan.lead_line
            .starts_with(&jesse_bridge::hostrun::land::handoff_line(&why)),
        "{}",
        plan.lead_line
    );
    assert!(plan.lead_line.contains(&cp.sha), "{}", plan.lead_line);
    assert_eq!(
        jesse_bridge::devjob::wants_normal_round(&v, Some(&report), false),
        Some(why)
    );
    assert_eq!(
        jesse_bridge::devjob::wants_normal_round(&v, Some(&report), true),
        None,
        "a Job that continued wants nothing yet"
    );
}

/// DJ76: what a finished Job's end says of a normal round. The agent asking on a line of its own
/// wants one; a Job whose own pull request merged wants none, whatever its words.
#[tokio::test(start_paused = true)]
async fn a_job_that_asks_wants_a_normal_round_unless_its_pull_request_merged() {
    let r = rig("asks");
    let v = capped_view(&r);
    let asked = |extra: &str| {
        parse_report(&format!(
            "agent output\nJESSE-DEV-REPORT\nstatus: ok\nrepo: o/n\nagent: claude\nbranch: \
             jesse/{}\npull_request: {PR}\n{extra}agent_final_message: Needs a normal round: the \
             schema change is too big.\nJESSE-DEV-REPORT-END\n",
            r.slug
        ))
        .unwrap()
    };
    let report = asked("");
    assert!(report.agent_final_message.is_some(), "{report:?}");
    assert_eq!(
        jesse_bridge::devjob::wants_normal_round(&v, Some(&report), false),
        Some(jesse_bridge::hostrun::land::ASKED_REASON.to_string())
    );
    let merged = asked(&format!("pull_requests: {PR} 0123abc\n"));
    assert_eq!(
        jesse_bridge::devjob::wants_normal_round(&v, Some(&merged), false),
        None
    );
}
